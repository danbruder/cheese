//! Cheese: online chess with a friend. Make a game, send the link, play.
//! One Rust binary serves the JSON RPC API, a websocket per game, and the
//! Elm app (embedded in release builds, read from disk in debug).

mod api;
mod app;
mod boards;
mod chat;
mod chess;
mod coach;
mod db;
mod engine;
mod friends;
mod game;
mod hub;
mod ladder;
mod leaderboard;
mod limits;
mod piper;
mod players;
mod presence;
mod store;
mod util;

use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::{stream::SplitSink, SinkExt, StreamExt};
use serde_json::{json, Value};
use std::time::Duration;
use tokio::sync::broadcast::error::TryRecvError;
use tokio::time::Instant;

use crate::api::Ctx;
use crate::app::App;
use crate::util::UserError;

fn env(key: &str) -> Option<String> {
    std::env::var(key).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();
    let path = env("DATABASE_PATH").unwrap_or_else(|| "data/cheese.db".into());
    let db = db::Db::open(&path)?;
    let secure = env("INSECURE_COOKIES").is_none() && !cfg!(debug_assertions);
    let piper = match (env("PIPER_URL"), env("PIPER_KEY")) {
        (Some(url), Some(key)) => Some(piper::Piper { url: url.trim_end_matches('/').into(), key }),
        _ => {
            tracing::info!("PIPER_URL and PIPER_KEY aren't both set: no video calls");
            None
        }
    };
    let app = App::new(db, piper, secure);
    app.hub.resume_counts()?;
    let port = env("PORT").unwrap_or_else(|| "8080".into());
    let addr = format!("0.0.0.0:{port}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!(%addr, db = %path, build = BUILD, "cheese is listening");
    axum::serve(listener, router(app))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}

fn router(app: App) -> Router {
    Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/version", get(version))
        .route("/rpc/{method}", post(rpc))
        .route("/ws/{id}", get(ws))
        .route("/live", get(live))
        .route("/assets/{*file}", get(asset))
        .route("/favicon.ico", get(|h: HeaderMap| async move { serve("icon.svg", &h) }))
        .route("/apple-touch-icon.png", get(|h: HeaderMap| async move { serve("icon-180.png", &h) }))
        .route("/g/{id}", get(game_page))
        .route("/f/{code}", get(friend_page))
        .route("/b/{id}", get(board_page))
        .route("/leaderboard", get(leaderboard_page))
        // At the root so it can keep every page offline.
        .route("/sw.js", get(|h: HeaderMap| async move { serve("sw.js", &h) }))
        .fallback(get(index))
        .with_state(app)
}

// ------------------------------------------------------------------ RPC

fn error_response(e: anyhow::Error) -> Response {
    if e.downcast_ref::<UserError>().is_some() {
        return (StatusCode::BAD_REQUEST, Json(json!({"error": e.to_string()}))).into_response();
    }
    tracing::error!(error = %format!("{e:#}"), "request failed");
    (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({"error": "Something went wrong on our end. Try again in a minute."}))).into_response()
}

fn with_cookies(mut res: Response, ctx: &Ctx) -> Response {
    for c in &ctx.set_cookies {
        if let Ok(v) = HeaderValue::from_str(c) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

/// Only same-site scripts can send `application/json` without a preflight,
/// so requiring it keeps other sites from posting here (CSRF).
fn is_json(headers: &HeaderMap) -> bool {
    headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("application/json"))
}

async fn rpc(State(app): State<App>, Path(method): Path<String>, headers: HeaderMap, body: Bytes) -> Response {
    if !is_json(&headers) {
        return (StatusCode::UNSUPPORTED_MEDIA_TYPE, Json(json!({"error": "expected application/json"}))).into_response();
    }
    let body: Value = if body.is_empty() {
        json!({})
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(_) => return (StatusCode::BAD_REQUEST, Json(json!({"error": "bad json"}))).into_response(),
        }
    };
    let mut ctx = match Ctx::load(&app, &headers) {
        Ok(c) => c,
        Err(e) => return error_response(e),
    };
    let res = match api::dispatch(&app, &mut ctx, &method, &body).await {
        Ok(v) => Json(v).into_response(),
        Err(e) => error_response(e),
    };
    with_cookies(res, &ctx)
}

// ------------------------------------------------------------ websocket

/// Cross-site pages can open sockets with our cookie: only allow our own.
fn same_site(headers: &HeaderMap) -> bool {
    let (Some(origin), Some(host)) = (headers.get(header::ORIGIN), headers.get(header::HOST)) else { return true };
    let (origin, host) = (origin.to_str().unwrap_or(""), host.to_str().unwrap_or(""));
    origin.strip_prefix("https://").or_else(|| origin.strip_prefix("http://")) == Some(host)
}

/// How often a socket is pinged. A laptop that goes to sleep or a phone that
/// loses its signal never closes its sockets: after `SILENCE` without even a
/// pong, its player isn't here any more.
const PING: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(30);

/// Pages can't see those pings, so to check their side of the connection they
/// send `PAGE_PING` and expect `PAGE_PONG` (static/index.html).
const PAGE_PING: &str = r#"{"type":"ping"}"#;
const PAGE_PONG: &str = r#"{"type":"pong"}"#;

/// Sends to a socket. False when it's gone, or takes nothing for a while.
async fn say(tx: &mut SplitSink<WebSocket, Message>, msg: impl Into<Message>) -> bool {
    matches!(tokio::time::timeout(Duration::from_secs(10), tx.send(msg.into())).await, Ok(Ok(())))
}

/// Every open page keeps one of these. It counts the player as online and
/// sends `api::live_view` whenever it changes. The page only listens.
async fn live(State(app): State<App>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    if !same_site(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match Ctx::peek(&app, &headers) {
        Some(p) => upgrade.on_upgrade(move |socket| live_loop(app, p.id, socket)),
        None => StatusCode::UNAUTHORIZED.into_response(),
    }
}

async fn live_loop(app: App, me: i64, socket: WebSocket) {
    let (mut tx, mut rx) = socket.split();
    let mut pulse = app.presence.subscribe();
    let _here = app.presence.arrive(me);
    let mut ping = tokio::time::interval_at(Instant::now() + PING, PING);
    let mut seen = Instant::now();
    let mut last = String::new();
    loop {
        pulse.borrow_and_update();
        match api::live_view(&app, me).map(|v| v.to_string()) {
            Ok(v) if v != last => {
                if !say(&mut tx, v.clone()).await {
                    return;
                }
                last = v;
            }
            Ok(_) => {}
            Err(e) => tracing::error!(error = %format!("{e:#}"), "live view failed"),
        }
        // Until something may have changed.
        loop {
            tokio::select! {
                msg = rx.next() => {
                    let Some(Ok(msg)) = msg else { return };
                    seen = Instant::now();
                    if matches!(&msg, Message::Text(t) if t.as_str() == PAGE_PING) && !say(&mut tx, PAGE_PONG).await {
                        return;
                    }
                }
                changed = pulse.changed() => {
                    if changed.is_err() {
                        return;
                    }
                    // Let a burst of changes settle into one update.
                    tokio::time::sleep(Duration::from_millis(150)).await;
                    break;
                }
                _ = ping.tick() => {
                    if seen.elapsed() > SILENCE || !say(&mut tx, Message::Ping(Bytes::new())).await {
                        return;
                    }
                }
            }
        }
    }
}

/// One socket per open game page. The server sends `{"type":"state"}`
/// snapshots; the page sends actions (`hub::Action`). One with a `key` is
/// answered `{"type":"ack","key":…}` once it's dealt with; until then the page
/// keeps it, and sends it again when it reconnects.
async fn ws(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap, upgrade: WebSocketUpgrade) -> Response {
    if !same_site(&headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let player = Ctx::peek(&app, &headers).map(|p| p.id);
    if let Some(board) = id.strip_prefix(boards::PREFIX) {
        let board = board.to_string();
        return match boards::owner(&app.db.read(), &board) {
            Ok(Some(_)) => upgrade.on_upgrade(move |socket| board_loop(app, board, player, socket)),
            Ok(None) => StatusCode::NOT_FOUND.into_response(),
            Err(e) => error_response(e),
        };
    }
    let room = match app.hub.room(&id) {
        Ok(Some(r)) => r,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(e) => return error_response(e),
    };
    upgrade.on_upgrade(move |socket| play(app, room, player, socket))
}

async fn play(app: App, room: std::sync::Arc<hub::Room>, player: Option<i64>, socket: WebSocket) {
    let (mut tx, mut rx) = socket.split();
    let mut changes = room.tx.subscribe();
    let mut typing = room.typing.subscribe();
    app.hub.connect(&room, player);
    let state = |app: &App| json!({"type": "state", "game": app.hub.view(&room, player)}).to_string();
    let mut ping = tokio::time::interval_at(Instant::now() + PING, PING);
    let mut seen = Instant::now();
    if say(&mut tx, state(&app)).await {
        'open: loop {
            tokio::select! {
                msg = rx.next() => {
                    let Some(Ok(msg)) = msg else { break };
                    seen = Instant::now();
                    let Message::Text(text) = msg else { continue };
                    if text.as_str() == PAGE_PING {
                        if !say(&mut tx, PAGE_PONG).await {
                            break;
                        }
                        continue;
                    }
                    let reply = match (player, serde_json::from_str::<hub::Action>(&text)) {
                        (None, _) => Some("Reload the page to play.".to_string()),
                        (_, Err(_)) => Some("That didn't make sense to the server.".to_string()),
                        (Some(p), Ok(hub::Action::Chat { .. })) if !app.limits.take("chat", &p.to_string(), limits::CHAT) => {
                            Some("That's a lot of messages. Wait a moment.".to_string())
                        }
                        (Some(p), Ok(action)) => app.hub.act(&room, p, action).err().map(|e| {
                            if e.downcast_ref::<UserError>().is_none() {
                                tracing::error!(error = %format!("{e:#}"), "game action failed");
                                "Something went wrong on our end.".to_string()
                            } else {
                                e.to_string()
                            }
                        }),
                    };
                    #[derive(serde::Deserialize)]
                    struct Keyed {
                        key: String,
                    }
                    let key = serde_json::from_str::<Keyed>(&text).ok().map(|k| k.key);
                    let mut out = vec![];
                    if let Some(message) = &reply {
                        out.push(json!({"type": "error", "message": message}).to_string());
                    }
                    if reply.is_some() || key.is_some() {
                        // The truth goes first, so a refused move snaps back
                        // and an ack never comes before what it's for. It
                        // stands in for any snapshots already due.
                        while !matches!(changes.try_recv(), Err(TryRecvError::Empty | TryRecvError::Closed)) {}
                        out.push(state(&app));
                    }
                    if let Some(key) = key {
                        out.push(json!({"type": "ack", "key": key}).to_string());
                    }
                    for m in out {
                        if !say(&mut tx, m).await {
                            break 'open;
                        }
                    }
                }
                changed = changes.recv() => {
                    if matches!(changed, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                        break;
                    }
                    if !say(&mut tx, state(&app)).await {
                        break;
                    }
                }
                who = typing.recv() => {
                    let side = match who {
                        Ok(w) if Some(w) != player => room.game.lock().unwrap().side_of(w),
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                        _ => None,
                    };
                    if let Some(side) = side {
                        let msg = json!({"type": "typing", "side": side.name()}).to_string();
                        if !say(&mut tx, msg).await {
                            break;
                        }
                    }
                }
                _ = ping.tick() => {
                    if seen.elapsed() > SILENCE || !say(&mut tx, Message::Ping(Bytes::new())).await {
                        break;
                    }
                }
            }
        }
    }
    app.hub.disconnect(&room, player);
}

/// What an action that failed says to the person.
fn problem(e: anyhow::Error) -> String {
    if e.downcast_ref::<UserError>().is_some() {
        return e.to_string();
    }
    tracing::error!(error = %format!("{e:#}"), "socket action failed");
    "Something went wrong on our end.".to_string()
}

/// One socket per open free-form board, like a game's: `{"type":"board"}`
/// snapshots out, `boards::Action` in.
async fn board_loop(app: App, id: String, player: Option<i64>, socket: WebSocket) {
    let room = match app.boards.arrive(&id, player) {
        Ok(Some(r)) => r,
        Ok(None) => return,
        Err(e) => {
            problem(e);
            return;
        }
    };
    let (mut tx, mut rx) = socket.split();
    let mut changes = room.tx.subscribe();
    let state = || {
        match app.boards.view(&room, player) {
            Ok(v) => json!({"type": "board", "board": v}),
            Err(e) => json!({"type": "error", "message": problem(e)}),
        }
        .to_string()
    };
    let mut ping = tokio::time::interval_at(Instant::now() + PING, PING);
    let mut seen = Instant::now();
    let mut out = vec![Message::Text(state().into())];
    'open: loop {
        for m in out.drain(..) {
            if !say(&mut tx, m).await {
                break 'open;
            }
        }
        tokio::select! {
            msg = rx.next() => {
                let Some(Ok(msg)) = msg else { break };
                seen = Instant::now();
                let Message::Text(text) = msg else { continue };
                if text.as_str() == PAGE_PING {
                    out.push(PAGE_PONG.into());
                    continue;
                }
                let failed = match (player, serde_json::from_str::<boards::Action>(&text)) {
                    (None, _) => Some("Reload the page first.".to_string()),
                    (_, Err(_)) => Some("That didn't make sense to the server.".to_string()),
                    (Some(p), Ok(action)) => app.boards.act(&room, p, action).err().map(problem),
                };
                if let Some(message) = failed {
                    // Send the truth back too, so a refused edit snaps back.
                    out.push(Message::Text(json!({"type": "error", "message": message}).to_string().into()));
                    out.push(Message::Text(state().into()));
                }
            }
            changed = changes.recv() => {
                if matches!(changed, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                    break;
                }
                out.push(Message::Text(state().into()));
            }
            _ = ping.tick() => {
                if seen.elapsed() > SILENCE {
                    break;
                }
                out.push(Message::Ping(Bytes::new()));
            }
        }
    }
    app.boards.leave(&room, player);
}

// ------------------------------------------------------------- frontend

#[cfg(embed_frontend)]
mod files {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));

    pub fn get(name: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
        let bytes: &'static [u8] = match name {
            "index.html" => include_bytes!("../static/index.html"),
            "app.css" => include_bytes!("../static/app.css"),
            "icon.svg" => include_bytes!("../static/icon.svg"),
            "icon-180.png" => include_bytes!("../static/icon-180.png"),
            "icon-192.png" => include_bytes!("../static/icon-192.png"),
            "icon-512.png" => include_bytes!("../static/icon-512.png"),
            "icon-maskable-512.png" => include_bytes!("../static/icon-maskable-512.png"),
            "manifest.webmanifest" => include_bytes!("../static/manifest.webmanifest"),
            "local.js" => include_bytes!("../static/local.js"),
            "sw.js" => include_bytes!("../static/sw.js"),
            "main.js" => include_bytes!(concat!(env!("OUT_DIR"), "/main.js")),
            "cheese.wasm" => include_bytes!(concat!(env!("OUT_DIR"), "/cheese.wasm")),
            other => embedded(other)?,
        };
        Some(bytes.into())
    }

    pub fn get_gz(name: &str) -> Option<&'static [u8]> {
        match name {
            "main.js" => Some(include_bytes!(concat!(env!("OUT_DIR"), "/main.js.gz"))),
            "app.css" => Some(include_bytes!(concat!(env!("OUT_DIR"), "/app.css.gz"))),
            "cheese.wasm" => Some(include_bytes!(concat!(env!("OUT_DIR"), "/cheese.wasm.gz"))),
            _ => None,
        }
    }

    pub const ETAG: Option<&str> = Some(concat!("\"", env!("CHEESE_BUILD_ID"), "\""));
}

#[cfg(not(embed_frontend))]
mod files {
    /// Built by `scripts/wasm.sh`.
    const WASM: &str = "local/target/wasm32-unknown-unknown/release/cheese_local.wasm";
    const PIECES: [&str; 12] = ["wK", "wQ", "wR", "wB", "wN", "wP", "bK", "bQ", "bR", "bB", "bN", "bP"];

    /// Dev: read from disk so frontend edits never need a Rust rebuild.
    pub fn get(name: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
        let root = env!("CARGO_MANIFEST_DIR");
        // pieces/<set>/<wK>.svg, with a plain set name (no path tricks).
        let piece = name
            .strip_prefix("pieces/")
            .and_then(|p| p.strip_suffix(".svg"))
            .and_then(|p| p.split_once('/'))
            .is_some_and(|(set, p)| !set.is_empty() && set.bytes().all(|b| b.is_ascii_lowercase() || b == b'-') && PIECES.contains(&p));
        let badge = name
            .strip_prefix("badges/")
            .and_then(|p| p.strip_suffix(".webp"))
            .is_some_and(|b| b.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'));
        let path = match name {
            "main.js" => format!("{root}/frontend/dist/main.js"),
            "cheese.wasm" => format!("{root}/{WASM}"),
            "index.html" | "app.css" | "icon.svg" | "icon-180.png" | "icon-192.png" | "icon-512.png" | "icon-maskable-512.png"
            | "manifest.webmanifest" | "local.js" | "sw.js" => {
                format!("{root}/static/{name}")
            }
            _ if piece || badge => format!("{root}/static/{name}"),
            _ => return None,
        };
        std::fs::read(path).ok().map(Into::into)
    }

    pub fn get_gz(_: &str) -> Option<&'static [u8]> {
        None
    }

    pub const ETAG: Option<&str> = None;
}

fn content_type(name: &str) -> &'static str {
    match name.rsplit('.').next() {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("webp") => "image/webp",
        Some("png") => "image/png",
        Some("webmanifest") => "application/manifest+json",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

fn serve(name: &str, req: &HeaderMap) -> Response {
    if let Some(etag) = files::ETAG {
        if req.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag) {
            return StatusCode::NOT_MODIFIED.into_response();
        }
    }
    let gzip_ok = req.get(header::ACCEPT_ENCODING).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("gzip"));
    let (body, gzipped): (Vec<u8>, bool) = match files::get_gz(name).filter(|_| gzip_ok) {
        Some(gz) => (gz.to_vec(), true),
        None => match files::get(name) {
            Some(b) => (b.into_owned(), false),
            None => return StatusCode::NOT_FOUND.into_response(),
        },
    };
    let mut res = body.into_response();
    let h = res.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(name)));
    // Pieces and badges never change; everything else revalidates against the build.
    let cache = if name.starts_with("pieces/") || name.starts_with("badges/") { "public, max-age=604800" } else { "no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    h.insert(header::VARY, HeaderValue::from_static("accept-encoding"));
    if gzipped {
        h.insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
    }
    if let Some(etag) = files::ETAG {
        h.insert(header::ETAG, HeaderValue::from_static(etag));
    }
    res
}

async fn asset(Path(file): Path<String>, headers: HeaderMap) -> Response {
    serve(&file, &headers)
}

/// Build id: set by build.rs for release builds, "dev" otherwise. Pages
/// poll `/version` and reload themselves after a deploy.
const BUILD: &str = match option_env!("CHEESE_BUILD_ID") {
    Some(b) => b,
    None => "dev",
};

async fn version() -> Response {
    ([(header::CACHE_CONTROL, "no-store")], BUILD).into_response()
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The app's page. Every visit gets the identity cookie here, so the game
/// socket that opens next already knows who you are.
fn page(app: &App, headers: &HeaderMap, title: &str, description: &str) -> Response {
    let ctx = match Ctx::load(app, headers) {
        Ok(c) => c,
        Err(e) => return error_response(e),
    };
    let Some(html) = files::get("index.html") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let html = String::from_utf8_lossy(&html)
        .replace("__BUILD__", BUILD)
        .replace("__PIPER__", &escape(app.piper.as_ref().map(|p| p.url.as_str()).unwrap_or_default()))
        .replace("__TITLE__", &escape(title))
        .replace("__DESCRIPTION__", &escape(description));
    let mut res = html.into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    with_cookies(res, &ctx)
}

const TAGLINE: &str = "Play chess with a friend online. Start a game, send the link, play. No sign up.";

async fn index(State(app): State<App>, headers: HeaderMap) -> Response {
    page(&app, &headers, "Cheese · play chess with a friend", TAGLINE)
}

async fn leaderboard_page(State(app): State<App>, headers: HeaderMap) -> Response {
    page(&app, &headers, "Leaderboard · Cheese", "Who wins the biggest share of their chess games.")
}

/// A shared link previews as an invitation from whoever made the game.
async fn game_page(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let host = (|| {
        let g = game::Game::load(&app.db.read(), &id).ok()??;
        let p = players::get(&app.db.read(), g.creator).ok()??;
        Some((p.name, g.status))
    })();
    match host {
        Some((name, game::Status::Waiting)) => page(&app, &headers, &format!("{name} challenges you · Cheese"), "Tap to take the open seat and play."),
        Some((name, _)) => page(&app, &headers, &format!("{name}'s game · Cheese"), "Watch the game live."),
        None => page(&app, &headers, "Cheese · play chess with a friend", TAGLINE),
    }
}

/// A shared board previews as its owner's.
async fn board_page(State(app): State<App>, Path(id): Path<String>, headers: HeaderMap) -> Response {
    let name = (|| {
        let conn = app.db.read();
        let owner = boards::owner(&conn, &id).ok()??;
        Some(players::get(&conn, owner).ok()??.name)
    })();
    match name {
        Some(name) => page(&app, &headers, &format!("{name}'s {} · Cheese", boards::NAME), "Watch the board live, and join the video call."),
        None => page(&app, &headers, "Cheese · play chess with a friend", TAGLINE),
    }
}

/// A friend link previews as an invitation from its owner.
async fn friend_page(State(app): State<App>, Path(code): Path<String>, headers: HeaderMap) -> Response {
    let owner = friends::by_code(&app.db.read(), &code).ok().flatten();
    match owner {
        Some((_, name)) => page(&app, &headers, &format!("Be friends with {name} · Cheese"), "Add each other, then play chess whenever you're both online."),
        None => page(&app, &headers, "Cheese · play chess with a friend", TAGLINE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use tower::ServiceExt;

    fn app() -> App {
        App::new(db::Db::temp(), Some(piper::Piper { url: "https://piper.example".into(), key: "a-key".into() }), false)
    }

    async fn send(app: &App, req: Request<Body>) -> (StatusCode, HeaderMap, Value) {
        let res = router(app.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let headers = res.headers().clone();
        let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, headers, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    fn rpc_req(method: &str, body: Value, cookie: Option<&str>) -> Request<Body> {
        let mut r = Request::post(format!("/rpc/{method}")).header("content-type", "application/json");
        if let Some(c) = cookie {
            r = r.header("cookie", c);
        }
        r.body(Body::from(body.to_string())).unwrap()
    }

    fn cookie_of(h: &HeaderMap) -> String {
        h.get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find(|c| c.starts_with("cheese_id="))
            .map(|c| c.split(';').next().unwrap().to_string())
            .expect("cookie")
    }

    #[tokio::test]
    async fn first_visit_is_a_guest_who_keeps_their_cookie() {
        let app = app();
        let (s, h, v) = send(&app, rpc_req("me", json!({}), None)).await;
        assert_eq!(s, StatusCode::OK);
        let c = cookie_of(&h);
        assert!(h.get(header::SET_COOKIE).unwrap().to_str().unwrap().contains("Max-Age=315360000"));
        let id = v["player"]["id"].clone();
        assert_eq!(v["player"]["claimed"], false);

        let (_, _, v) = send(&app, rpc_req("setName", json!({"name": "Dan"}), Some(&c))).await;
        assert_eq!(v["player"]["name"], "Dan");
        let (_, _, v) = send(&app, rpc_req("me", json!({}), Some(&c))).await;
        assert_eq!(v["player"]["id"], id);
        assert_eq!(v["player"]["name"], "Dan");

        let (s, _, v) = send(&app, rpc_req("createGame", json!({"clock": "5+0", "color": "white"}), Some(&c))).await;
        assert_eq!(s, StatusCode::OK);
        let gid = v["id"].as_str().unwrap().to_string();
        let (_, _, v) = send(&app, rpc_req("me", json!({}), Some(&c))).await;
        assert_eq!(v["games"][0]["id"], gid.as_str());
        assert_eq!(v["games"][0]["status"], "waiting");

        // Claim, then sign in from a second browser that played as a guest.
        let (s, _, v) = send(&app, rpc_req("claim", json!({"name": "Dan", "password": "hunter22"}), Some(&c))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let (_, h2, _) = send(&app, rpc_req("me", json!({}), None)).await;
        let c2 = cookie_of(&h2);
        send(&app, rpc_req("createGame", json!({"clock": "none", "color": "random"}), Some(&c2))).await;
        let (s, _, _) = send(&app, rpc_req("setName", json!({"name": "dan"}), Some(&c2))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "claimed");
        let (_, _, v) = send(&app, rpc_req("searchNames", json!({"name": "da"}), Some(&c2))).await;
        assert_eq!(v["people"], json!([{"id": id, "name": "Dan"}]));
        assert_eq!(send(&app, rpc_req("askFriend", json!({"name": "nobody"}), Some(&c2))).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(send(&app, rpc_req("askFriend", json!({"name": "Dan"}), Some(&c))).await.0, StatusCode::BAD_REQUEST, "yourself");
        assert_eq!(send(&app, rpc_req("askFriend", json!({"name": "dan"}), Some(&c2))).await.0, StatusCode::OK);
        let me = id.as_i64().unwrap();
        assert_eq!(friends::list(&app.db.read(), me).unwrap()[0].status, "incoming");
        send(&app, rpc_req("removeFriend", json!({"id": friends::list(&app.db.read(), me).unwrap()[0].id}), Some(&c))).await;
        let (s, _, v) = send(&app, rpc_req("leaderboard", json!({}), Some(&c))).await;
        assert_eq!((s, &v["players"], &v["you"]), (StatusCode::OK, &json!([]), &Value::Null));
        assert_eq!((&v["ladder"]["players"], &v["ladder"]["you"]["rank"]["name"]), (&json!([]), &json!("Bronze I")));
        let wrong = || rpc_req("signIn", json!({"name": "Dan", "password": "nope"}), Some(&c2));
        let (s, _, v) = send(&app, wrong()).await;
        assert_eq!((s, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some(players::WRONG)));
        let (s, h3, v) = send(&app, rpc_req("signIn", json!({"name": "dan", "password": "hunter22"}), Some(&c2))).await;
        assert_eq!(s, StatusCode::OK);
        assert_eq!(v["player"]["id"], id);
        let c3 = cookie_of(&h3);
        let (_, _, v) = send(&app, rpc_req("me", json!({}), Some(&c3))).await;
        assert_eq!(v["games"].as_array().unwrap().len(), 2, "the guest's game came along");

        // Guessing runs out, even with the right password at last.
        for _ in 0..9 {
            send(&app, wrong()).await;
        }
        let (s, _, _) = send(&app, rpc_req("signIn", json!({"name": "Dan", "password": "hunter22"}), None)).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);

        let (s, _, v) = send(&app, rpc_req("nope", json!({}), Some(&c3))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert!(v["error"].is_string());
        let form = Request::post("/rpc/me").header("content-type", "text/plain").body(Body::empty()).unwrap();
        assert_eq!(send(&app, form).await.0, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }

    #[tokio::test]
    async fn preferences_follow_the_account() {
        let app = app();
        let prefs = |coach: bool| json!({"coach": coach, "coachHelp": false, "moves": true, "chat": false});
        let (_, h, v) = send(&app, rpc_req("me", json!({}), None)).await;
        let c = cookie_of(&h);
        assert_eq!(v["player"]["prefs"], Value::Null);
        assert_eq!(send(&app, rpc_req("setPrefs", json!({"coach": 1}), Some(&c))).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(send(&app, rpc_req("setPrefs", prefs(false), Some(&c))).await.0, StatusCode::OK);
        let (_, _, v) = send(&app, rpc_req("me", json!({}), Some(&c))).await;
        assert_eq!(v["player"]["prefs"], prefs(false));
        let login = json!({"name": "Dan", "password": "hunter22"});
        send(&app, rpc_req("claim", login.clone(), Some(&c))).await;

        // Another browser, set up differently as a guest: the account's win.
        let (_, h, _) = send(&app, rpc_req("setPrefs", prefs(true), None)).await;
        let (_, _, v) = send(&app, rpc_req("signIn", login, Some(&cookie_of(&h)))).await;
        assert_eq!(v["player"]["prefs"], prefs(false));

        // An account that never chose takes the guest's.
        let login = json!({"name": "Ann", "password": "hunter22"});
        send(&app, rpc_req("claim", login.clone(), None)).await;
        let (_, h, _) = send(&app, rpc_req("setPrefs", prefs(true), None)).await;
        let (_, _, v) = send(&app, rpc_req("signIn", login, Some(&cookie_of(&h)))).await;
        assert_eq!(v["player"]["prefs"], prefs(true));
    }

    #[tokio::test]
    async fn offline_games_upload_once_and_only_if_legal() {
        let app = app();
        let (_, h, _) = send(&app, rpc_req("me", json!({}), None)).await;
        let c = cookie_of(&h);
        // Scholar's mate, played offline with the coach.
        let game = json!({
            "localId": "local-1", "level": 2, "you": "white", "coach": true,
            "moves": ["e2e4", "e7e5", "f1c4", "b8c6", "d1h5", "g8f6", "h5f7"],
            "status": "over", "reason": "checkmate",
            "notes": [{"ply": 7, "verdict": "best", "text": "Checkmate! Well played.", "eval": 2000}],
        });
        let (s, _, v) = send(&app, rpc_req("importGame", game.clone(), Some(&c))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let id = v["id"].as_str().unwrap().to_string();
        let (_, _, again) = send(&app, rpc_req("importGame", game, Some(&c))).await;
        assert_eq!(again["id"], id.as_str(), "same game, same id");
        let (_, _, me) = send(&app, rpc_req("me", json!({}), Some(&c))).await;
        assert_eq!(me["games"].as_array().unwrap().len(), 1);
        assert_eq!(me["games"][0]["result"], "1-0");
        assert_eq!(me["games"][0]["black"], "Sharp Cheddar");
        assert_eq!(store::notes(&app.db.read(), &id).unwrap().len(), 1);

        let bad = json!({"localId": "local-2", "level": 1, "you": "white", "moves": ["e2e5"], "status": "active"});
        assert_eq!(send(&app, rpc_req("importGame", bad, Some(&c))).await.0, StatusCode::BAD_REQUEST);
        let resigned = json!({"localId": "local-3", "level": 1, "you": "black", "moves": ["e2e4", "e7e5", "g1f3"], "status": "over", "reason": "resignation"});
        let (_, _, v) = send(&app, rpc_req("importGame", resigned, Some(&c))).await;
        let g = game::Game::load(&app.db.read(), v["id"].as_str().unwrap()).unwrap().unwrap();
        assert_eq!(g.result.as_deref(), Some("1-0"));
    }

    #[tokio::test]
    async fn serves_health_and_version() {
        let app = app();
        let res = router(app.clone()).oneshot(Request::get("/healthz").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let res = router(app).oneshot(Request::get("/version").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    /// A free-form board: its owner moves things, and someone with the link
    /// watches and joins the call.
    #[tokio::test]
    async fn a_board_to_watch() {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as M};
        let app = app();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(std::future::IntoFuture::into_future(axum::serve(listener, router(app.clone()))));
        let (_, h, _) = send(&app, rpc_req("setName", json!({"name": "Ann"}), None)).await;
        let ann = cookie_of(&h);
        let (_, h, _) = send(&app, rpc_req("setName", json!({"name": "Bo"}), None)).await;
        let bo = cookie_of(&h);
        let (_, _, v) = send(&app, rpc_req("myBoard", json!({}), Some(&ann))).await;
        let id = format!("b-{}", v["id"].as_str().unwrap());
        let connect = |id: &str, cookie: &str| {
            let mut req = format!("ws://{addr}/ws/{id}").into_client_request().unwrap();
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
            async move { tokio_tungstenite::connect_async(req).await.map(|c| c.0) }
        };
        async fn until<S>(ws: &mut S, ok: impl Fn(&Value) -> bool) -> Value
        where
            S: futures_util::Stream<Item = Result<M, tokio_tungstenite::tungstenite::Error>> + Unpin,
        {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if let M::Text(t) = ws.next().await.expect("open").unwrap() {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        if ok(&v) {
                            return v;
                        }
                    }
                }
            })
            .await
            .expect("in time")
        }
        assert!(connect("b-nope", &ann).await.is_err());
        let mut a = connect(&id, &ann).await.unwrap();
        assert_eq!(until(&mut a, |_| true).await["board"]["mine"], true);
        let mut b = connect(&id, &bo).await.unwrap();
        let v = until(&mut b, |_| true).await;
        assert_eq!((&v["board"]["mine"], &v["board"]["owner"]), (&json!(false), &json!("Ann")));
        until(&mut a, |v| v["board"]["watchers"] == json!({"count": 1, "names": ["Bo"]})).await;

        let knights = "n".repeat(64);
        let set = json!({"type": "set", "board": knights, "last": [1, 2]}).to_string();
        b.send(M::Text(set.clone().into())).await.unwrap();
        until(&mut b, |v| v["type"] == "error").await;
        assert_ne!(until(&mut b, |_| true).await["board"]["board"], knights.as_str());
        a.send(M::Text(set.into())).await.unwrap();
        assert_eq!(until(&mut b, |v| v["board"]["board"] == knights.as_str()).await["board"]["last"], json!([1, 2]));

        let ticket = |c: &str| rpc_req("callTicket", json!({"id": id}), Some(c));
        assert_eq!(send(&app, ticket(&bo)).await.0, StatusCode::BAD_REQUEST, "nobody to join yet");
        assert_eq!(send(&app, ticket(&ann)).await.0, StatusCode::OK);
        a.send(M::Text(r#"{"type":"call","on":true}"#.into())).await.unwrap();
        until(&mut b, |v| v["board"]["call"] == json!({"id": id, "you": false, "them": true, "others": ["Ann"]})).await;
        assert_eq!(send(&app, ticket(&bo)).await.0, StatusCode::OK);
        drop(a);
        until(&mut b, |v| v["board"]["ownerHere"] == false && v["board"]["call"]["them"] == false).await;
        assert_eq!(send(&app, ticket(&bo)).await.0, StatusCode::BAD_REQUEST, "Ann's gone");

        let (s, _, v) = send(&app, rpc_req("saveSetup", json!({"name": "Knights", "board": knights}), Some(&ann))).await;
        assert_eq!((s, &v["setups"][0]["name"]), (StatusCode::OK, &json!("Knights")));
        let (_, _, theirs) = send(&app, rpc_req("setups", json!({}), Some(&bo))).await;
        assert_eq!(theirs["setups"], json!([]));
        let (_, _, v) = send(&app, rpc_req("deleteSetup", json!({"id": v["setups"][0]["id"]}), Some(&ann))).await;
        assert_eq!(v["setups"], json!([]));
    }

    /// A page on a bad connection: its ping is answered, and what it sends
    /// again after reconnecting is acked but counts once.
    #[tokio::test]
    async fn pings_and_acks() {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as M};
        let app = app();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(std::future::IntoFuture::into_future(axum::serve(listener, router(app.clone()))));
        let (_, h, _) = send(&app, rpc_req("setName", json!({"name": "Ann"}), None)).await;
        let ann = cookie_of(&h);
        let me = Ctx::peek(&app, &HeaderMap::from_iter([(header::COOKIE, ann.parse().unwrap())])).unwrap().id;
        let bo = players::create_guest(&app.db.write()).unwrap().0.id;
        let mut g = game::Game::new(me, chess::Side::White, None);
        g.join(bo).unwrap();
        let id = g.id.clone();
        g.save(&app.db.write()).unwrap();
        for path in ["/live".to_string(), format!("/ws/{id}"), format!("/ws/{id}")] {
            let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
            req.headers_mut().insert("cookie", ann.parse().unwrap());
            let mut ws = tokio_tungstenite::connect_async(req).await.unwrap().0;
            let mut say = vec![PAGE_PING.to_string()];
            let mut want = vec![json!({"type": "pong"})];
            if path != "/live" {
                say.push(json!({"type": "move", "uci": "e2e4", "ply": 0, "key": "a"}).to_string());
                say.push(json!({"type": "chat", "text": "hi", "key": "b"}).to_string());
                want.extend([json!({"type": "ack", "key": "a"}), json!({"type": "ack", "key": "b"})]);
            }
            for m in say {
                ws.send(M::Text(m.into())).await.unwrap();
            }
            let mut last = Value::Null;
            for w in want {
                loop {
                    let m = tokio::time::timeout(Duration::from_secs(5), ws.next()).await.expect("in time").unwrap().unwrap();
                    let M::Text(t) = m else { continue };
                    let v: Value = serde_json::from_str(&t).unwrap();
                    assert_ne!(v["type"], "error", "{v}");
                    if v == w {
                        break;
                    }
                    last = v;
                }
            }
            if path != "/live" {
                assert_eq!((last["game"]["moves"].as_array().unwrap().len(), last["game"]["chat"].as_array().unwrap().len()), (1, 1));
            }
        }
    }

    /// Friends by link, seeing each other online, and starting a game.
    #[tokio::test]
    async fn friends_invite_each_other() {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as M};
        type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;
        let app = app();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(std::future::IntoFuture::into_future(axum::serve(listener, router(app.clone()))));
        let connect = |path: String, cookie: String| async move {
            let mut req = format!("ws://{addr}{path}").into_client_request().unwrap();
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
            tokio_tungstenite::connect_async(req).await.map(|c| c.0)
        };
        async fn until(ws: &mut Ws, ok: impl Fn(&Value) -> bool) -> Value {
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    if let M::Text(t) = ws.next().await.expect("open").unwrap() {
                        let v: Value = serde_json::from_str(&t).unwrap();
                        if ok(&v) {
                            return v;
                        }
                    }
                }
            })
            .await
            .expect("in time")
        }

        let (_, h, v) = send(&app, rpc_req("me", json!({}), None)).await;
        let (ann, ann_id) = (cookie_of(&h), v["player"]["id"].clone());
        let (_, h, v) = send(&app, rpc_req("me", json!({}), None)).await;
        let (bo, bo_id) = (cookie_of(&h), v["player"]["id"].clone());
        send(&app, rpc_req("setName", json!({"name": "Bo"}), Some(&bo))).await;
        assert!(connect("/live".into(), "cheese_id=nobody".into()).await.is_err());

        let mut a = connect("/live".into(), ann.clone()).await.unwrap();
        until(&mut a, |v| v["friends"] == json!([])).await;
        let invite = json!({"id": bo_id, "clock": "5+0", "color": "white"});
        let (s, _, _) = send(&app, rpc_req("invite", invite.clone(), Some(&ann))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "not friends yet");

        let (_, _, v) = send(&app, rpc_req("friendCode", json!({}), Some(&ann))).await;
        let link = json!({"code": v["code"]});
        let (_, _, v) = send(&app, rpc_req("friendLink", link.clone(), Some(&bo))).await;
        assert_eq!(v["status"], "none");
        send(&app, rpc_req("addByLink", link, Some(&bo))).await;
        let v = until(&mut a, |v| v["friends"][0]["status"] == "friend").await;
        assert_eq!(v["friends"][0], json!({"id": bo_id, "name": "Bo", "status": "friend", "online": false, "game": null, "board": null}));
        let (s, _, _) = send(&app, rpc_req("invite", invite.clone(), Some(&ann))).await;
        assert_eq!(s, StatusCode::BAD_REQUEST, "not online");

        let mut b = connect("/live".into(), bo.clone()).await.unwrap();
        until(&mut a, |v| v["friends"][0]["online"] == true).await;

        // Not now: Ann's told.
        let (s, _, v) = send(&app, rpc_req("invite", invite.clone(), Some(&ann))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        let first = v["id"].as_str().unwrap().to_string();
        let mut game = connect(format!("/ws/{first}"), ann.clone()).await.unwrap();
        until(&mut game, |v| v["game"]["invited"] == json!({"name": "Bo", "declined": false})).await;
        let v = until(&mut b, |v| v["invites"][0]["game"] == first.as_str()).await;
        assert_eq!(v["invites"][0]["you"], "black");
        assert_eq!(v["invites"][0]["clock"], json!({"base": 300000, "inc": 0}));
        let no = json!({"id": first, "accept": false});
        assert_eq!(send(&app, rpc_req("answerInvite", no.clone(), Some(&ann))).await.0, StatusCode::BAD_REQUEST, "not Ann's to answer");
        assert_eq!(send(&app, rpc_req("answerInvite", no, Some(&bo))).await.0, StatusCode::OK);
        let v = until(&mut game, |v| v["game"]["status"] == "over").await;
        assert_eq!(v["game"]["invited"]["declined"], true);
        until(&mut b, |v| v["invites"] == json!([])).await;

        // An invite stops ringing when Ann leaves, and rings again after.
        let (_, _, v) = send(&app, rpc_req("invite", invite.clone(), Some(&ann))).await;
        let second = v["id"].as_str().unwrap().to_string();
        let mut game = connect(format!("/ws/{second}"), ann.clone()).await.unwrap();
        until(&mut b, |v| v["invites"][0]["game"] == second.as_str()).await;
        game.close(None).await.unwrap();
        until(&mut b, |v| v["invites"] == json!([])).await;
        let mut game = connect(format!("/ws/{second}"), ann.clone()).await.unwrap();
        until(&mut b, |v| v["invites"][0]["game"] == second.as_str()).await;

        // Bo asks Ann at the same time: they get the one game.
        let (_, _, v) = send(&app, rpc_req("invite", json!({"id": ann_id, "clock": "none", "color": "white"}), Some(&bo))).await;
        assert_eq!(v["id"], second.as_str());
        let v = until(&mut game, |v| v["game"]["status"] == "active").await;
        assert_eq!(v["game"]["black"]["name"], "Bo");
        assert_eq!(v["game"]["friend"], "friend");

        // Ann's at her Cheese Board: Bo sees it, and she can ask him over.
        let ask = || rpc_req("inviteToBoard", json!({"id": bo_id}), Some(&ann));
        assert_eq!(send(&app, ask()).await.0, StatusCode::BAD_REQUEST, "not at her board");
        let (_, _, v) = send(&app, rpc_req("myBoard", json!({}), Some(&ann))).await;
        let board = v["id"].as_str().unwrap().to_string();
        let mut desk = connect(format!("/ws/b-{board}"), ann.clone()).await.unwrap();
        until(&mut b, |v| v["friends"][0]["board"] == board.as_str()).await;
        assert_eq!(send(&app, ask()).await.0, StatusCode::OK);
        until(&mut b, |v| v["boardInvites"][0]["board"] == board.as_str()).await;
        until(&mut desk, |v| v["board"]["asked"] == json!([bo_id])).await;
        send(&app, rpc_req("declineBoard", json!({"id": board}), Some(&bo))).await;
        until(&mut b, |v| v["boardInvites"] == json!([])).await;
        until(&mut desk, |v| v["board"]["declined"] == json!([bo_id]) && v["board"]["asked"] == json!([])).await;
        assert_eq!(send(&app, ask()).await.0, StatusCode::OK, "again");
        until(&mut b, |v| v["boardInvites"][0]["board"] == board.as_str()).await;
        let mut guest = connect(format!("/ws/b-{board}"), bo.clone()).await.unwrap();
        until(&mut b, |v| v["boardInvites"] == json!([])).await;
        until(&mut desk, |v| v["board"]["here"] == json!([bo_id]) && v["board"]["asked"] == json!([])).await;
        let v = until(&mut guest, |_| true).await;
        assert_eq!((&v["board"]["here"], &v["board"]["asked"]), (&json!([]), &json!([])));
        // She leaves: nothing to jump into, though Bo's still there.
        drop(desk);
        until(&mut b, |v| v["friends"][0]["board"] == Value::Null).await;
        drop(guest);

        let _bo_game = connect(format!("/ws/{second}"), bo.clone()).await.unwrap();
        until(&mut a, |v| v["friends"][0]["game"] == second.as_str()).await;

        // Unfriended, it shows in the open game, where you can ask again.
        send(&app, rpc_req("removeFriend", json!({"id": bo_id}), Some(&ann))).await;
        until(&mut game, |v| v["game"]["friend"] == "none").await;
        send(&app, rpc_req("addFriend", json!({"id": second}), Some(&ann))).await;
        until(&mut b, |v| v["friends"][0]["status"] == "incoming").await;
        send(&app, rpc_req("acceptFriend", json!({"id": ann_id}), Some(&bo))).await;
        until(&mut a, |v| v["friends"][0]["status"] == "friend").await;
        drop(b);
        until(&mut a, |v| v["friends"][0]["online"] == false).await;
    }

    /// Two browsers play over real sockets.
    #[tokio::test]
    async fn two_players_over_websockets() {
        use tokio_tungstenite::tungstenite::{client::IntoClientRequest, Message as M};
        let app = app();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(std::future::IntoFuture::into_future(axum::serve(listener, router(app.clone()))));

        let (_, h, _) = send(&app, rpc_req("me", json!({}), None)).await;
        let alice = cookie_of(&h);
        let (_, h, _) = send(&app, rpc_req("me", json!({}), None)).await;
        let bob = cookie_of(&h);
        let (_, _, v) = send(&app, rpc_req("createGame", json!({"clock": "3+2", "color": "white"}), Some(&alice))).await;
        let id = v["id"].as_str().unwrap().to_string();

        let connect = |cookie: String| {
            let mut req = format!("ws://{addr}/ws/{id}").into_client_request().unwrap();
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
            async move { tokio_tungstenite::connect_async(req).await.unwrap().0 }
        };
        async fn next_state(ws: &mut tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>) -> Value {
            loop {
                let t = match ws.next().await {
                    Some(Ok(M::Text(t))) => t,
                    Some(Ok(_)) => continue,
                    _ => panic!("socket closed"),
                };
                let v: Value = serde_json::from_str(&t).unwrap();
                if v["type"] == "state" {
                    return v["game"].clone();
                }
            }
        }
        let mut a = connect(alice).await;
        let g = next_state(&mut a).await;
        assert_eq!(g["status"], "waiting");
        assert_eq!(g["you"], "white");

        let bob_too = bob.clone();
        let mut b = connect(bob).await;
        let g = next_state(&mut b).await;
        assert_eq!(g["you"], Value::Null);
        b.send(M::Text(r#"{"type":"join"}"#.into())).await.unwrap();
        let mut g = next_state(&mut b).await;
        while g["status"] != "active" {
            g = next_state(&mut b).await;
        }
        assert_eq!(g["you"], "black");
        assert!(g["legal"].as_array().unwrap().is_empty(), "not black's turn");

        a.send(M::Text(r#"{"type":"move","uci":"e2e4"}"#.into())).await.unwrap();
        let mut g = next_state(&mut b).await;
        while g["moves"].as_array().unwrap().is_empty() {
            g = next_state(&mut b).await;
        }
        assert_eq!(g["sans"][0], "e4");
        assert_eq!(g["legal"].as_array().unwrap().len(), 20);

        // A friend with the link watches: named to the players, no moves of
        // their own, and part of the chat.
        assert_eq!(g["watchers"], json!({"count": 0, "names": []}));
        let (_, h, _) = send(&app, rpc_req("setName", json!({"name": "Cleo"}), None)).await;
        let cleo = cookie_of(&h);
        let ticket = |c: &str| rpc_req("callTicket", json!({"id": id}), Some(c));
        let mut c = connect(cleo.clone()).await;
        let seen = next_state(&mut c).await;
        assert_eq!((&seen["you"], &seen["watchers"]["count"], &seen["sans"][0]), (&Value::Null, &json!(0), &json!("e4")));
        assert!(seen["legal"].as_array().unwrap().is_empty());
        while g["watchers"]["count"] != 1 {
            g = next_state(&mut b).await;
        }
        assert_eq!(g["watchers"]["names"], json!(["Cleo"]));
        c.send(M::Text(r#"{"type":"chat","text":"go Bob"}"#.into())).await.unwrap();
        while g["chat"].as_array().unwrap().is_empty() {
            g = next_state(&mut b).await;
        }
        assert_eq!((&g["chat"][0]["name"], &g["chat"][0]["side"]), (&json!("Cleo"), &Value::Null));
        assert_eq!(send(&app, ticket(&cleo)).await.0, StatusCode::BAD_REQUEST, "nobody to join yet");

        // A video call: each player hears about the other joining it, and
        // people watching can join them.
        assert_eq!(g["call"], json!({"id": id, "you": false, "them": false, "others": []}));
        a.send(M::Text(r#"{"type":"call","on":true}"#.into())).await.unwrap();
        let mut g = next_state(&mut b).await;
        while g["call"]["them"] != true {
            g = next_state(&mut b).await;
        }
        let (s, _, v) = send(&app, rpc_req("callTicket", json!({"id": id}), Some(&bob_too))).await;
        assert_eq!(s, StatusCode::OK, "{v}");
        assert_eq!(v["ticket"].as_str().unwrap().split('.').count(), 3);
        assert_eq!(send(&app, ticket(&cleo)).await.0, StatusCode::OK);
        c.send(M::Text(r#"{"type":"call","on":true}"#.into())).await.unwrap();
        while g["call"]["others"].as_array().unwrap().len() < 2 {
            g = next_state(&mut b).await;
        }
        assert_eq!(g["call"]["others"][1], "Cleo", "players first");
        a.send(M::Text(r#"{"type":"call","on":false}"#.into())).await.unwrap();
        while g["call"]["them"] != false {
            g = next_state(&mut b).await;
        }
        assert_eq!(g["call"]["others"], json!(["Cleo"]));
        assert_eq!(send(&app, ticket(&cleo)).await.0, StatusCode::BAD_REQUEST, "only while a player is in");
        drop(c);
        while g["watchers"]["count"] != 0 || g["call"]["others"] != json!([]) {
            g = next_state(&mut b).await;
        }

        // An illegal move gets an error and the current state back.
        b.send(M::Text(r#"{"type":"move","uci":"e7e4"}"#.into())).await.unwrap();
        loop {
            let Some(Ok(M::Text(t))) = b.next().await else { panic!() };
            let v: Value = serde_json::from_str(&t).unwrap();
            if v["type"] == "error" {
                assert_eq!(v["message"], "illegal move");
                break;
            }
        }

        // Other sites can't open sockets with our cookie.
        let mut req = format!("ws://{addr}/ws/{id}").into_client_request().unwrap();
        req.headers_mut().insert("origin", "https://evil.example".parse().unwrap());
        assert!(tokio_tungstenite::connect_async(req).await.is_err());
    }
}

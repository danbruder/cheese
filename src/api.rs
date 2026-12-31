//! The JSON RPC methods (`POST /rpc/{method}`) and the cookie that says who
//! you are. There is no log in: the first request from a browser makes a
//! guest player and a ten-year cookie. Claiming a name adds a password.

use anyhow::Result;
use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::App;
use crate::boards;
use crate::chess::Side;
use crate::friends;
use crate::game::{self, Game, TimeControl};
use crate::hub::Action;
use crate::ladder;
use crate::leaderboard;
use crate::limits::{self, Rule};
use crate::players::{self, Player};
use crate::store;
use crate::util::oops;

pub const COOKIE: &str = "cheese_id";
const TEN_YEARS: i64 = 10 * 365 * 24 * 3600;

pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
        .filter(|v| !v.is_empty())
}

pub struct Ctx {
    pub player: Player,
    pub token: String,
    pub ip: String,
    pub set_cookies: Vec<String>,
}

impl Ctx {
    /// Who this is, without making anyone (sockets can't set cookies).
    pub fn peek(app: &App, headers: &HeaderMap) -> Option<Player> {
        let t = cookie(headers, COOKIE)?;
        players::by_token(&app.db.read(), &t).ok().flatten()
    }

    /// Who this is; a first visit makes a guest and sets the cookie.
    pub fn load(app: &App, headers: &HeaderMap) -> Result<Ctx> {
        if let Some(t) = cookie(headers, COOKIE) {
            if let Some(p) = players::by_token(&app.db.read(), &t)? {
                let mut ctx = Ctx { player: p, token: t.clone(), ip: limits::client_ip(headers), set_cookies: vec![] };
                // Re-issue so the ten years count from the last visit.
                ctx.set_session(app, &t);
                return Ok(ctx);
            }
        }
        let (p, t) = players::create_guest(&app.db.write())?;
        let mut ctx = Ctx { player: p, token: t.clone(), ip: limits::client_ip(headers), set_cookies: vec![] };
        ctx.set_session(app, &t);
        Ok(ctx)
    }

    fn set_session(&mut self, app: &App, token: &str) {
        let secure = if app.secure_cookies { "; Secure" } else { "" };
        self.set_cookies.push(format!("{COOKIE}={token}; Path=/; Max-Age={TEN_YEARS}; HttpOnly; SameSite=Lax{secure}"));
    }
}

/// What every open page is kept up to date with (`/live`): your friends and
/// what they're up to, people you could add, and games you're invited to.
pub fn live_view(app: &App, me: i64) -> Result<Value> {
    let conn = app.db.read();
    let friends = friends::list(&conn, me)?;
    let played = friends::played(&conn, me, 4)?;
    let invites = friends::invites(&conn, me)?;
    drop(conn);
    let playing = app.hub.playing();
    let boards = app.boards.open();
    // From friends only, by the name in your list.
    let board_invites = app.boards.invites(me).into_iter().filter_map(|(board, from)| {
        let friend = friends.iter().find(|f| f.id == from && f.status == "friend")?;
        Some(json!({"board": board, "name": friend.name}))
    });
    Ok(json!({
        "friends": friends.iter().map(|f| {
            let friend = f.status == "friend";
            json!({
                "id": f.id,
                "name": f.name,
                "status": f.status,
                // Only friends see what you're up to.
                "online": friend && app.presence.online(f.id),
                "game": playing.get(&f.id).filter(|_| friend),
                // Their Cheese Board, while they're at it.
                "board": boards.get(&f.id).filter(|_| friend),
            })
        }).collect::<Vec<_>>(),
        "played": played.iter().map(|(game, name)| json!({"game": game, "name": name})).collect::<Vec<_>>(),
        "boardInvites": board_invites.collect::<Vec<_>>(),
        // An invite rings for as long as your friend is there waiting.
        "invites": invites.iter().filter(|i| app.hub.is_here(&i.game, i.from)).map(|i| json!({
            "game": i.game,
            "name": i.name,
            "clock": i.clock.map(|(b, inc)| json!({"base": b, "inc": inc})),
            "you": i.you,
        })).collect::<Vec<_>>(),
    }))
}

/// Two players' friendship changed: show it in their lists and any game
/// they have open.
fn friends_changed(app: &App, me: i64, them: i64) {
    app.hub.player_changed(me);
    app.hub.player_changed(them);
    app.presence.bump();
}

fn player_json(p: &Player) -> Value {
    json!({"id": p.id, "name": p.name, "email": p.email, "claimed": p.claimed(), "prefs": p.prefs})
}

#[derive(Deserialize)]
struct NameIn {
    name: String,
}

#[derive(Deserialize)]
struct CreateIn {
    clock: String,
    color: String,
    /// Set to play the computer at this level.
    #[serde(default)]
    level: Option<u8>,
    /// With a level: coach me as I play.
    #[serde(default)]
    coach: Option<bool>,
}

#[derive(Deserialize)]
struct CallIn {
    /// The game.
    id: String,
}

#[derive(Deserialize)]
struct FriendIn {
    /// The other player.
    id: i64,
}

#[derive(Deserialize)]
struct SetupId {
    id: i64,
}

#[derive(Deserialize)]
struct CodeIn {
    code: String,
}

#[derive(Deserialize)]
struct InviteIn {
    /// The friend.
    id: i64,
    clock: String,
    color: String,
}

#[derive(Deserialize)]
struct AnswerIn {
    /// The game.
    id: String,
    accept: bool,
}

#[derive(Deserialize)]
struct SetupIn {
    name: String,
    board: String,
}

/// A game against the computer played offline, uploaded on return.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportIn {
    local_id: String,
    level: u8,
    you: String,
    #[serde(default)]
    coach: bool,
    moves: Vec<String>,
    status: String,
    #[serde(default)]
    reason: Option<String>,
    #[serde(default)]
    notes: Vec<Value>,
}

/// Replays an offline game through the same rules as a live one, so only
/// a game that could have happened gets in. Uploading the same game twice
/// gives the same id.
fn import_game(app: &App, me: i64, b: ImportIn) -> Result<Option<String>> {
    let id = crate::util::sha256(&format!("offline:{me}:{}", b.local_id))[..8].to_string();
    if Game::load(&app.db.read(), &id)?.is_some() {
        return Ok(Some(id));
    }
    if b.reason.as_deref() == Some("aborted") {
        return Ok(None);
    }
    if !crate::engine::LEVELS.iter().any(|(l, _)| *l == b.level) {
        return Err(oops("Pick a computer level."));
    }
    if b.moves.len() > 1500 || b.notes.len() > 1500 {
        return Err(oops("That game is too long."));
    }
    let side = Side::parse(&b.you).ok_or_else(|| oops("Which side were you?"))?;
    let bot = players::bot(&app.db.write(), b.level)?;
    let mut g = Game::new(me, side, None);
    g.id = id.clone();
    g.join(bot)?;
    g.bot = Some((side.other(), b.level));
    g.coach = b.coach;
    for (i, m) in b.moves.iter().enumerate() {
        let who = if i.is_multiple_of(2) == (side == Side::White) { me } else { bot };
        g.play(who, m, 0).map_err(|_| oops("That game doesn't add up."))?;
    }
    if g.status == game::Status::Active && b.status == "over" {
        match b.reason.as_deref() {
            Some("resignation") => g.resign(me, 0)?,
            Some("agreement") => {
                g.offer_draw(me, 0)?;
                g.offer_draw(bot, 0)?;
            }
            _ => {}
        }
    }
    let conn = app.db.write();
    g.save(&conn)?;
    if g.coach {
        for n in b.notes.iter().filter(|n| n["ply"].as_u64().is_some_and(|p| p >= 1 && p as usize <= g.pos.moves.len())) {
            store::save_note_json(&conn, &id, n)?;
        }
    }
    Ok(Some(id))
}

#[derive(Deserialize)]
struct Credentials {
    /// A claimed name, or the email of an account from before those.
    #[serde(alias = "email")]
    name: String,
    password: String,
}

/// Yes or not now to a friend's invite. Not now ends the waiting game, and
/// tells them so.
fn answer(app: &App, me: i64, game: &str, accept: bool) -> Result<()> {
    let from = friends::invites(&app.db.read(), me)?.into_iter().find(|i| i.game == game).map(|i| i.from);
    let gone = || oops("That invite has gone.");
    let from = from.ok_or_else(gone)?;
    let room = app.hub.room(game)?.ok_or_else(gone)?;
    if accept {
        return app.hub.act(&room, me, Action::Join);
    }
    friends::decline(&app.db.write(), game)?;
    app.hub.act(&room, from, Action::Abort)
}

fn limit(app: &App, what: &'static str, key: &str, rule: Rule) -> Result<()> {
    if app.limits.take(what, key, rule) {
        return Ok(());
    }
    Err(oops("That's a lot of tries. Wait a few minutes, then try again."))
}

fn parse<T: serde::de::DeserializeOwned>(body: &Value) -> Result<T> {
    serde_json::from_value(body.clone()).map_err(|e| oops(format!("bad request: {e}")))
}

/// How many of your games are sent at once; the home page asks for more as it needs them.
const GAMES_PART: i64 = 48;

#[derive(Deserialize)]
struct GamesIn {
    offset: i64,
}

pub async fn dispatch(app: &App, ctx: &mut Ctx, method: &str, body: &Value) -> Result<Value> {
    let me = ctx.player.id;
    match method {
        "me" => {
            let conn = app.db.read();
            let games = store::list_for(&conn, me, GAMES_PART, 0)?;
            let total = store::count_for(&conn, me)?;
            drop(conn);
            let _ = players::touch(&app.db.write(), me);
            Ok(json!({"player": player_json(&ctx.player), "games": games, "total": total}))
        }
        "games" => {
            let b: GamesIn = parse(body)?;
            let conn = app.db.read();
            Ok(json!({
                "games": store::list_for(&conn, me, GAMES_PART, b.offset.max(0))?,
                "total": store::count_for(&conn, me)?,
            }))
        }
        "setName" => {
            let b: NameIn = parse(body)?;
            let name = players::rename(&app.db.write(), me, &b.name)?;
            ctx.player.name = name;
            app.hub_rename(me);
            Ok(json!({"player": player_json(&ctx.player)}))
        }
        "setPrefs" => {
            let b: players::Prefs = parse(body)?;
            players::set_prefs(&app.db.write(), me, &b)?;
            Ok(json!({}))
        }
        "suggestName" => Ok(json!({"name": players::suggested_name()})),
        "createGame" => {
            let b: CreateIn = parse(body)?;
            let coach = b.coach.unwrap_or(false) && b.level.is_some();
            // Coached games have no clock: take your time, take moves back.
            let tc = if coach { None } else { TimeControl::parse(&b.clock)? };
            let side = game::pick_side(&b.color);
            let mut g = Game::new(me, side, tc);
            if let Some(level) = b.level {
                if !crate::engine::LEVELS.iter().any(|(l, _)| *l == level) {
                    return Err(oops("Pick a computer level."));
                }
                let bot = players::bot(&app.db.write(), level)?;
                g.join(bot)?;
                g.bot = Some((side.other(), level));
                g.coach = coach;
            }
            let id = g.id.clone();
            app.hub.create(g)?;
            Ok(json!({"id": id}))
        }
        "importGame" => {
            let b: ImportIn = parse(body)?;
            Ok(json!({"id": import_game(app, me, b)?}))
        }
        // Into the game's video call: its players any time, and anyone
        // watching (they have the link) while a player is in it.
        "callTicket" => {
            let b: CallIn = parse(body)?;
            let piper = app.piper.as_ref().ok_or_else(|| oops("Video calls aren't set up here."))?;
            if let Some(board) = b.id.strip_prefix(boards::PREFIX) {
                let owner = boards::owner(&app.db.read(), board)?.ok_or_else(|| oops("There's no such board."))?;
                if owner != me && !app.boards.call_is_on(board, owner) {
                    return Err(oops("Nobody's on video here right now."));
                }
                return Ok(json!({"ticket": piper.ticket(&b.id, me, &ctx.player.name)}));
            }
            let game = Game::load(&app.db.read(), &b.id)?.ok_or_else(|| oops("There's no such game."))?;
            let call = game.call().ok_or_else(|| oops("This game has no video call."))?;
            if game.side_of(me).is_none() && !app.hub.call_is_on(call) {
                return Err(oops("The players aren't on video right now."));
            }
            Ok(json!({"ticket": piper.ticket(call, me, &ctx.player.name)}))
        }
        // Your own free-form board (its link stays the same).
        "myBoard" => Ok(json!({"id": boards::mine(&app.db.write(), me)?})),
        // Ask a friend who's online over to it.
        "inviteToBoard" => {
            let b: FriendIn = parse(body)?;
            app.boards.invite(me, b.id)?;
            Ok(json!({}))
        }
        "declineBoard" => {
            let b: CallIn = parse(body)?;
            app.boards.decline(me, &b.id);
            Ok(json!({}))
        }
        "setups" => Ok(json!({"setups": boards::setups(&app.db.read(), me)?})),
        "saveSetup" => {
            let b: SetupIn = parse(body)?;
            let conn = app.db.write();
            boards::save_setup(&conn, me, &b.name, &b.board)?;
            Ok(json!({"setups": boards::setups(&conn, me)?}))
        }
        "deleteSetup" => {
            let b: SetupId = parse(body)?;
            let conn = app.db.write();
            boards::delete_setup(&conn, me, b.id)?;
            Ok(json!({"setups": boards::setups(&conn, me)?}))
        }
        "leaderboard" => {
            let conn = app.db.read();
            let board = leaderboard::board(&conn, me, 100)?;
            let mut players = json!(board.players);
            for p in players.as_array_mut().into_iter().flatten() {
                p["rank"] = ladder::rank_of(&conn, p["id"].as_i64().unwrap_or_default())?;
            }
            let ladder = ladder::view(&conn, me, &ctx.player.name, ladder::season(), 100)?;
            Ok(json!({"players": players, "you": board.you, "ladder": ladder}))
        }
        // Someone's page.
        "player" => {
            let b: FriendIn = parse(body)?;
            let page = ladder::player(&app.db.read(), me, b.id, ladder::season())?;
            page.ok_or_else(|| oops("There's no such player."))
        }
        // Your friend link's secret.
        "friendCode" => {
            let code = friends::code(&app.db.write(), me)?;
            Ok(json!({"code": code}))
        }
        // Whose friend link this is, before you take it up.
        "friendLink" => {
            let b: CodeIn = parse(body)?;
            let conn = app.db.read();
            let (them, name) = friends::by_code(&conn, &b.code)?.ok_or_else(|| oops("That friend link doesn't work. Ask for a new one."))?;
            let status = if them == me { "you" } else { friends::between(&conn, me, them)? };
            Ok(json!({"name": name, "status": status}))
        }
        "addByLink" => {
            let b: CodeIn = parse(body)?;
            let them = friends::add_by_code(&app.db.write(), me, &b.code)?;
            friends_changed(app, me, them);
            Ok(json!({}))
        }
        // Ask the person you played in this game.
        "addFriend" => {
            let b: CallIn = parse(body)?;
            let game = Game::load(&app.db.read(), &b.id)?.ok_or_else(|| oops("There's no such game."))?;
            let them = game.side_of(me).and_then(|s| game.player(s.other())).filter(|_| game.bot.is_none());
            let them = them.ok_or_else(|| oops("You can only add people you've played."))?;
            friends::ask(&app.db.write(), me, them)?;
            friends_changed(app, me, them);
            Ok(json!({}))
        }
        // Claimed names, as you type one.
        "searchNames" => {
            let b: NameIn = parse(body)?;
            limit(app, "search", &ctx.ip, limits::SEARCH)?;
            let people = players::search(&app.db.read(), me, &b.name, 8)?;
            Ok(json!({"people": people.iter().map(|(id, name)| json!({"id": id, "name": name})).collect::<Vec<_>>()}))
        }
        // Ask someone by their claimed name.
        "askFriend" => {
            let b: NameIn = parse(body)?;
            let them = players::claimed_by(&app.db.read(), &b.name)?.ok_or_else(|| oops("Nobody has claimed that name."))?;
            if them == me {
                return Err(oops("That's you!"));
            }
            limit(app, "ask", &ctx.ip, limits::ASK)?;
            friends::ask(&app.db.write(), me, them)?;
            friends_changed(app, me, them);
            Ok(json!({}))
        }
        "acceptFriend" => {
            let b: FriendIn = parse(body)?;
            friends::accept(&app.db.write(), me, b.id)?;
            friends_changed(app, me, b.id);
            Ok(json!({}))
        }
        "removeFriend" => {
            let b: FriendIn = parse(body)?;
            friends::remove(&app.db.write(), me, b.id)?;
            friends_changed(app, me, b.id);
            Ok(json!({}))
        }
        // Start a game with a friend who's online: it pops up on their page.
        "invite" => {
            let b: InviteIn = parse(body)?;
            let tc = TimeControl::parse(&b.clock)?;
            let conn = app.db.read();
            if friends::between(&conn, me, b.id)? != "friend" {
                return Err(oops("You can only invite friends."));
            }
            let theirs = friends::invites(&conn, me)?.into_iter().find(|i| i.from == b.id && app.hub.is_here(&i.game, i.from));
            let mine: Vec<String> = friends::invites(&conn, b.id)?.into_iter().filter(|i| i.from == me).map(|i| i.game).collect();
            drop(conn);
            // They're already waiting for you: that's a yes from both.
            if let Some(i) = theirs {
                answer(app, me, &i.game, true)?;
                return Ok(json!({"id": i.game}));
            }
            if !app.presence.online(b.id) {
                return Err(oops("They're not online right now."));
            }
            // One invite at a time: a new one replaces the last.
            for id in mine {
                if let Some(room) = app.hub.room(&id)? {
                    let _ = app.hub.act(&room, me, Action::Abort);
                }
            }
            let g = Game::new(me, game::pick_side(&b.color), tc);
            let id = g.id.clone();
            app.hub.create(g)?;
            friends::invite(&app.db.write(), &id, b.id)?;
            Ok(json!({"id": id}))
        }
        "answerInvite" => {
            let b: AnswerIn = parse(body)?;
            answer(app, me, &b.id, b.accept)?;
            Ok(json!({"id": b.id}))
        }
        "claim" => {
            let b: Credentials = parse(body)?;
            players::check_claim(&app.db.read(), me, &b.name, &b.password)?;
            limit(app, "claim", &ctx.ip, limits::CLAIM)?;
            let hash = players::hash(b.password).await?;
            let p = players::claim(&app.db.write(), me, &b.name, &hash)?;
            ctx.player = p;
            app.hub_rename(me);
            Ok(json!({"player": player_json(&ctx.player)}))
        }
        "signIn" => {
            let b: Credentials = parse(body)?;
            let guest = (!ctx.player.claimed()).then_some(me);
            // Per IP, and per name from anywhere, so guessing someone's
            // password takes years.
            let key = players::key_of(&b.name);
            if !app.limits.has("login-name", &key, limits::LOGIN_NAME) {
                return Err(oops("That's a lot of tries. Wait a few minutes, then try again."));
            }
            limit(app, "login", &ctx.ip, limits::LOGIN_IP)?;
            let found = players::account(&app.db.read(), &b.name)?;
            let id = match found {
                Some((id, hash)) => players::verify(b.password, hash).await.then_some(id),
                None => None,
            };
            let Some(id) = id else {
                app.limits.take("login-name", &key, limits::LOGIN_NAME);
                return Err(oops(players::WRONG));
            };
            let (p, token) = players::sign_in(&mut app.db.write(), guest, id)?;
            let old = std::mem::replace(&mut ctx.token, token.clone());
            let _ = players::sign_out(&app.db.write(), &old);
            ctx.set_cookies.clear();
            ctx.set_session(app, &token);
            ctx.player = p;
            app.presence.bump();
            Ok(json!({"player": player_json(&ctx.player)}))
        }
        "signOut" => {
            players::sign_out(&app.db.write(), &ctx.token)?;
            let (p, t) = players::create_guest(&app.db.write())?;
            ctx.set_cookies.clear();
            ctx.set_session(app, &t);
            ctx.player = p;
            ctx.token = t;
            Ok(json!({"player": player_json(&ctx.player)}))
        }
        _ => Err(oops(format!("no such method {method}"))),
    }
}

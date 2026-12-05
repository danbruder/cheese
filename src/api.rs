//! The JSON RPC methods (`POST /rpc/{method}`) and the cookie that says who
//! you are. There is no log in: the first request from a browser makes a
//! guest player and a ten-year cookie. Claiming adds an email and password.

use anyhow::Result;
use axum::http::HeaderMap;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::app::App;
use crate::game::{self, Game, TimeControl};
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
                let mut ctx = Ctx { player: p, token: t.clone(), set_cookies: vec![] };
                // Re-issue so the ten years count from the last visit.
                ctx.set_session(app, &t);
                return Ok(ctx);
            }
        }
        let (p, t) = players::create_guest(&app.db.write())?;
        let mut ctx = Ctx { player: p, token: t.clone(), set_cookies: vec![] };
        ctx.set_session(app, &t);
        Ok(ctx)
    }

    fn set_session(&mut self, app: &App, token: &str) {
        let secure = if app.secure_cookies { "; Secure" } else { "" };
        self.set_cookies.push(format!("{COOKIE}={token}; Path=/; Max-Age={TEN_YEARS}; HttpOnly; SameSite=Lax{secure}"));
    }
}

fn player_json(p: &Player) -> Value {
    json!({"id": p.id, "name": p.name, "email": p.email, "claimed": p.claimed()})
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
struct Credentials {
    email: String,
    password: String,
}

fn parse<T: serde::de::DeserializeOwned>(body: &Value) -> Result<T> {
    serde_json::from_value(body.clone()).map_err(|e| oops(format!("bad request: {e}")))
}

pub async fn dispatch(app: &App, ctx: &mut Ctx, method: &str, body: &Value) -> Result<Value> {
    let me = ctx.player.id;
    match method {
        "me" => {
            let conn = app.db.read();
            let games = store::list_for(&conn, me, 50)?;
            drop(conn);
            let _ = players::touch(&app.db.write(), me);
            Ok(json!({"player": player_json(&ctx.player), "games": games}))
        }
        "setName" => {
            let b: NameIn = parse(body)?;
            let name = players::rename(&app.db.write(), me, &b.name)?;
            ctx.player.name = name;
            app.hub_rename(me);
            Ok(json!({"player": player_json(&ctx.player)}))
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
        "claim" => {
            let b: Credentials = parse(body)?;
            let p = players::claim(&app.db.write(), me, &b.email, &b.password)?;
            ctx.player = p;
            Ok(json!({"player": player_json(&ctx.player)}))
        }
        "signIn" => {
            let b: Credentials = parse(body)?;
            let guest = (!ctx.player.claimed()).then_some(me);
            let (p, token) = players::sign_in(&mut app.db.write(), guest, &b.email, &b.password)?;
            let old = std::mem::replace(&mut ctx.token, token.clone());
            let _ = players::sign_out(&app.db.write(), &old);
            ctx.set_cookies.clear();
            ctx.set_session(app, &token);
            ctx.player = p;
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

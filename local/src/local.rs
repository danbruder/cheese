//! A game against the computer kept on this device. The page stores each
//! game as a `Saved` (JSON in localStorage) and sends it back with every
//! request; the rules are the server's own (`game.rs`), so a local game
//! plays exactly like an online one.
//!
//! Requests are `{"op": ..., ...}`; answers are JSON objects, with `error`
//! set when the request was refused.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chess::{Position, Side};
use crate::coach::{self, Hint};
use crate::engine;
use crate::game::{pick_side, Game, Names, Status};
use crate::util::now_ms;

/// The person and the computer, as players of a local game.
const YOU: i64 = 1;
const BOT: i64 = 2;

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Saved {
    pub id: String,
    /// The person's side.
    pub you: String,
    pub level: u8,
    pub coach: bool,
    pub name: String,
    pub moves: Vec<String>,
    pub status: String,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub draw_offer: Option<String>,
    #[serde(default)]
    pub rematch_offer: Option<String>,
    #[serde(default)]
    pub rematch_id: Option<String>,
    /// Coach notes on the person's moves, by ply.
    #[serde(default)]
    pub notes: Vec<Value>,
    #[serde(default)]
    pub hint: Option<Value>,
    /// The coach's grades for every move on your turn.
    #[serde(default)]
    pub ranks: Option<Value>,
    #[serde(default)]
    pub updated: i64,
}

impl Saved {
    fn side(&self) -> Side {
        Side::parse(&self.you).unwrap_or(Side::White)
    }

    fn game(&self) -> anyhow::Result<Game> {
        let you = self.side();
        let mut g = Game::new(YOU, you, None);
        g.id = self.id.clone();
        match you {
            Side::White => g.black = Some(BOT),
            Side::Black => g.white = Some(BOT),
        }
        g.status = Status::parse(&self.status);
        g.result = self.result.clone();
        g.reason = self.reason.clone();
        g.pos = Position::replay(&self.moves)?;
        g.draw_offer = self.draw_offer.as_deref().and_then(Side::parse);
        g.rematch_offer = self.rematch_offer.as_deref().and_then(Side::parse);
        g.rematch_id = self.rematch_id.clone();
        g.bot = Some((you.other(), self.level));
        g.coach = self.coach;
        g.hint = self.hint.as_ref().and_then(|h| {
            Some(Hint {
                ply: h["ply"].as_u64()? as usize,
                uci: h["uci"].as_str()?.into(),
                san: h["san"].as_str()?.into(),
                nudge: h["nudge"].as_str()?.into(),
            })
        });
        g.ranks = self.ranks.clone().and_then(|r| serde_json::from_value(r).ok());
        Ok(g)
    }

    /// Takes the game's new state, and forgets notes on moves taken back.
    fn update(&mut self, g: &Game) {
        self.moves = g.pos.moves.clone();
        self.status = g.status.name().into();
        self.result = g.result.clone();
        self.reason = g.reason.clone();
        self.draw_offer = g.draw_offer.map(|s| s.name().into());
        self.rematch_offer = g.rematch_offer.map(|s| s.name().into());
        self.rematch_id = g.rematch_id.clone();
        self.hint = g.hint.as_ref().map(Hint::json);
        self.ranks = g.ranks.as_ref().map(|r| r.json());
        let plies = self.moves.len() as u64;
        self.notes.retain(|n| n["ply"].as_u64().is_some_and(|p| p <= plies));
        self.updated = now_ms();
    }

    /// The snapshot the app draws, the same shape the server sends.
    pub fn view(&self) -> Value {
        let Ok(g) = self.game() else { return Value::Null };
        let bot = Some((engine::level_name(self.level).to_string(), false));
        let you = Some((self.name.clone(), false));
        let names = match self.side() {
            Side::White => Names { white: you, black: bot },
            Side::Black => Names { white: bot, black: you },
        };
        let mut v = g.view(Some(YOU), &names, &|_| true, now_ms());
        v["chat"] = json!([]);
        v["notes"] = if v["coached"] == true { Value::Array(self.notes.clone()) } else { json!([]) };
        v["local"] = json!(true);
        v
    }

    /// One line for the home page, the same shape as the server's list.
    pub fn summary(&self) -> Value {
        let board = Position::replay(&self.moves).ok().and_then(|p| p.boards.last().cloned()).unwrap_or_default();
        let bot = engine::level_name(self.level);
        let (white, black) = if self.side() == Side::White { (&self.name[..], bot) } else { (bot, &self.name[..]) };
        json!({
            "id": self.id,
            "status": self.status,
            "result": self.result,
            "reason": self.reason,
            "clock": null,
            "plies": self.moves.len(),
            "board": board,
            "turn": if self.moves.len().is_multiple_of(2) { "white" } else { "black" },
            "updatedAt": self.updated.to_string(),
            "white": white,
            "black": black,
            "you": self.you,
        })
    }
}

fn new_game(id: &str, level: u8, color: &str, coach: bool, name: &str) -> Saved {
    let mut s = Saved {
        id: id.into(),
        you: pick_side(color).name().into(),
        level: level.clamp(1, 3),
        coach,
        name: if name.trim().is_empty() { "You".into() } else { name.trim().into() },
        moves: vec![],
        status: Status::Active.name().into(),
        result: None,
        reason: None,
        draw_offer: None,
        rematch_offer: None,
        rematch_id: None,
        notes: vec![],
        hint: None,
        ranks: None,
        updated: 0,
    };
    s.updated = now_ms();
    s
}

#[derive(Deserialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Action {
    Move { uci: String },
    Resign,
    Abort,
    OfferDraw,
    DeclineDraw,
    Rematch,
    TakeBack,
}

/// Applies the person's action, and the computer's answer to a draw offer
/// or a rematch, as the server's hub does.
fn act(s: &mut Saved, action: Action) -> anyhow::Result<(Option<Saved>, Option<Value>)> {
    let mut g = s.game()?;
    let now = now_ms();
    let before = s.moves.clone();
    let mut review = None;
    let mut created = None;
    let (bot_side, _) = g.bot.expect("a local game has the computer");
    match action {
        Action::Move { uci } => {
            g.play(YOU, &uci, now)?;
            if g.coach {
                review = Some(json!({"moves": before, "uci": uci}));
            }
        }
        Action::Resign => g.resign(YOU, now)?,
        Action::Abort => g.abort(YOU)?,
        Action::OfferDraw => {
            g.offer_draw(YOU, now)?;
            if g.draw_offer == Some(bot_side.other()) {
                if g.pos.score_for(bot_side) <= -150 {
                    g.offer_draw(BOT, now)?;
                } else {
                    g.decline_draw(BOT)?;
                }
            }
        }
        Action::DeclineDraw => g.decline_draw(YOU)?,
        Action::Rematch => {
            g.rematch(YOU)?;
            if let Some(next) = g.rematch(BOT)? {
                let n = new_game(&format!("local-{}", crate::util::token(10)), s.level, next.side_of(YOU).unwrap_or(Side::White).name(), s.coach, &s.name);
                g.rematch_id = Some(n.id.clone());
                created = Some(n);
            }
        }
        Action::TakeBack => g.take_back(YOU)?,
    }
    s.update(&g);
    Ok((created, review))
}

/// The computer's move, if it's its turn in `s` and nothing changed since
/// it started thinking at `expect`.
fn bot_play(s: &mut Saved, uci: &str, expect: &[String]) -> anyhow::Result<bool> {
    let mut g = s.game()?;
    let Some((side, _)) = g.bot else { return Ok(false) };
    if s.moves != expect || g.status != Status::Active || g.pos.turn() != side {
        return Ok(false);
    }
    g.play(BOT, uci, now_ms())?;
    s.update(&g);
    Ok(true)
}

fn moves_of(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|m| m.as_str().map(String::from)).collect()).unwrap_or_default()
}

fn state(req: &Value) -> anyhow::Result<Saved> {
    Ok(serde_json::from_value(req["state"].clone())?)
}

fn answer(s: &Saved) -> Value {
    json!({"state": s, "view": s.view()})
}

fn run(req: &Value) -> anyhow::Result<Value> {
    let op = req["op"].as_str().unwrap_or("");
    Ok(match op {
        "new" => {
            let s = new_game(
                req["id"].as_str().unwrap_or("local"),
                req["level"].as_u64().unwrap_or(1) as u8,
                req["color"].as_str().unwrap_or("random"),
                req["coach"].as_bool().unwrap_or(false),
                req["name"].as_str().unwrap_or(""),
            );
            answer(&s)
        }
        "view" => answer(&state(req)?),
        "summary" => json!({"summary": state(req)?.summary()}),
        "act" => {
            let mut s = state(req)?;
            let action: Action = serde_json::from_value(req["action"].clone())?;
            match act(&mut s, action) {
                Ok((created, review)) => {
                    let mut a = answer(&s);
                    a["created"] = json!(created);
                    a["review"] = json!(review);
                    a
                }
                Err(e) => json!({"error": e.to_string(), "state": s, "view": s.view()}),
            }
        }
        // The slow ones (run in a worker): the computer's move, a coach
        // note on a move, a hint.
        "think" => {
            let pos = Position::replay(&moves_of(&req["moves"]))?;
            json!({"uci": pos.engine_move(req["level"].as_u64().unwrap_or(1) as u8)})
        }
        "review" => {
            let pos = Position::replay(&moves_of(&req["moves"]))?;
            json!({"note": coach::review(&pos, req["uci"].as_str().unwrap_or("")).map(|n| n.json())})
        }
        "hint" => {
            let pos = Position::replay(&moves_of(&req["moves"]))?;
            json!({"hint": coach::hint(&pos).map(|h| h.json())})
        }
        "ranks" => {
            let pos = Position::replay(&moves_of(&req["moves"]))?;
            json!({"ranks": coach::ranks(&pos).map(|r| r.json())})
        }
        // Putting their answers into a game, unless it moved on meanwhile.
        "play" => {
            let mut s = state(req)?;
            let played = bot_play(&mut s, req["uci"].as_str().unwrap_or(""), &moves_of(&req["expect"]))?;
            let mut a = answer(&s);
            a["changed"] = json!(played);
            a
        }
        "addNote" => {
            let mut s = state(req)?;
            let note = req["note"].clone();
            let line = moves_of(&req["line"]);
            let ply = note["ply"].as_u64().unwrap_or(0) as usize;
            let fits = ply > 0 && line.len() == ply && s.moves.len() >= ply && s.moves[..ply] == line[..];
            if fits {
                s.notes.retain(|n| n["ply"].as_u64() != Some(ply as u64));
                s.notes.push(note);
                s.notes.sort_by_key(|n| n["ply"].as_u64());
            }
            let mut a = answer(&s);
            a["changed"] = json!(fits);
            a
        }
        "setHint" => {
            let mut s = state(req)?;
            let fits = s.moves == moves_of(&req["moves"]) && s.status == "active";
            if fits {
                s.hint = Some(req["hint"].clone()).filter(|h| !h.is_null());
            }
            let mut a = answer(&s);
            a["changed"] = json!(fits);
            a
        }
        "setRanks" => {
            let mut s = state(req)?;
            let fits = s.moves == moves_of(&req["moves"]) && s.status == "active";
            if fits {
                s.ranks = Some(req["ranks"].clone()).filter(|r| !r.is_null());
            }
            let mut a = answer(&s);
            a["changed"] = json!(fits);
            a
        }
        _ => return Err(anyhow::anyhow!("unknown op {op:?}")),
    })
}

pub fn handle(input: &[u8]) -> String {
    let res = serde_json::from_slice::<Value>(input).map_err(anyhow::Error::from).and_then(|req| run(&req));
    match res {
        Ok(v) => v.to_string(),
        Err(e) => json!({"error": e.to_string()}).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(req: Value) -> Value {
        serde_json::from_str(&handle(req.to_string().as_bytes())).unwrap()
    }

    #[test]
    fn plays_a_coached_game() {
        let a = call(json!({"op": "new", "id": "local-1", "level": 1, "color": "white", "coach": true, "name": "Dan"}));
        assert_eq!(a["view"]["you"], "white");
        assert_eq!(a["view"]["coached"], true);
        assert_eq!(a["view"]["black"]["bot"], true);
        assert_eq!(a["view"]["legal"].as_array().unwrap().len(), 20);

        let a = call(json!({"op": "act", "state": a["state"], "action": {"type": "move", "uci": "e2e4"}}));
        assert!(a["error"].is_null(), "{a}");
        assert_eq!(a["review"]["uci"], "e2e4");
        assert_eq!(a["view"]["turn"], "black");
        let bad = call(json!({"op": "act", "state": a["state"], "action": {"type": "move", "uci": "d2d4"}}));
        assert_eq!(bad["error"], "It's not your turn.");

        let t = call(json!({"op": "think", "moves": ["e2e4"], "level": 2}));
        let uci = t["uci"].as_str().unwrap();
        let n = call(json!({"op": "review", "moves": [], "uci": "e2e4"}));
        assert_eq!(n["note"]["ply"], 1);

        let stale = call(json!({"op": "play", "state": a["state"], "uci": uci, "expect": []}));
        assert_eq!(stale["changed"], false);
        let b = call(json!({"op": "play", "state": a["state"], "uci": uci, "expect": ["e2e4"]}));
        assert_eq!(b["changed"], true);
        assert_eq!(b["view"]["moves"].as_array().unwrap().len(), 2);

        let c = call(json!({"op": "addNote", "state": b["state"], "note": n["note"], "line": ["e2e4"]}));
        assert_eq!(c["view"]["notes"].as_array().unwrap().len(), 1);

        let h = call(json!({"op": "hint", "moves": c["state"]["moves"]}));
        let r = call(json!({"op": "ranks", "moves": c["state"]["moves"]}));
        let rs = call(json!({"op": "setRanks", "state": c["state"], "ranks": r["ranks"], "moves": c["state"]["moves"]}));
        assert!(rs["view"]["ranks"]["moves"].as_object().is_some_and(|m| !m.is_empty()), "{}", rs["view"]);
        let d = call(json!({"op": "setHint", "state": c["state"], "hint": h["hint"], "moves": c["state"]["moves"]}));
        assert!(d["view"]["hint"]["san"].is_string(), "{}", d["view"]);

        let e = call(json!({"op": "act", "state": d["state"], "action": {"type": "takeBack"}}));
        assert_eq!(e["view"]["moves"].as_array().unwrap().len(), 0);
        assert_eq!(e["view"]["notes"].as_array().unwrap().len(), 0, "notes on taken-back moves go");
        assert!(e["view"]["hint"].is_null());

        let s = call(json!({"op": "summary", "state": e["state"]}));
        assert_eq!(s["summary"]["white"], "Dan");
        assert_eq!(s["summary"]["black"], "Mild Cheddar");
    }

    #[test]
    fn resign_and_rematch_swaps_colours() {
        let a = call(json!({"op": "new", "id": "local-2", "level": 3, "color": "black", "coach": false, "name": ""}));
        assert_eq!(a["view"]["coached"], false);
        let t = call(json!({"op": "think", "moves": [], "level": 3}));
        let b = call(json!({"op": "play", "state": a["state"], "uci": t["uci"], "expect": []}));
        let b = call(json!({"op": "act", "state": b["state"], "action": {"type": "move", "uci": "e7e5"}}));
        let r = call(json!({"op": "act", "state": b["state"], "action": {"type": "resign"}}));
        assert_eq!(r["view"]["result"], "1-0");
        let m = call(json!({"op": "act", "state": r["state"], "action": {"type": "rematch"}}));
        let next = &m["created"];
        assert_eq!(next["you"], "white");
        assert_eq!(m["view"]["rematchId"], next["id"]);
    }
}

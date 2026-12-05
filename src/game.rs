//! A game: who plays which side, the moves, the clocks and how it ended.
//! Every action checks the rules and the clocks on the server; the browser
//! only ever sends a move or a request and draws what comes back.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::chess::{Ending, Position, Side};
use crate::db::now;
use crate::util::{oops, random_u32, token};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Waiting,
    Active,
    Over,
}

impl Status {
    fn name(self) -> &'static str {
        match self {
            Status::Waiting => "waiting",
            Status::Active => "active",
            Status::Over => "over",
        }
    }
    fn parse(s: &str) -> Status {
        match s {
            "waiting" => Status::Waiting,
            "active" => Status::Active,
            _ => Status::Over,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeControl {
    pub base_ms: i64,
    pub inc_ms: i64,
}

impl TimeControl {
    /// "5+3" is five minutes plus three seconds a move. Anything else
    /// (including "none") is no clock.
    pub fn parse(s: &str) -> Result<Option<TimeControl>> {
        if s.is_empty() || s == "none" {
            return Ok(None);
        }
        let (m, i) = s.split_once('+').ok_or_else(|| oops("Pick a time control."))?;
        let mins: f64 = m.trim().parse().map_err(|_| oops("Pick a time control."))?;
        let inc: i64 = i.trim().parse().map_err(|_| oops("Pick a time control."))?;
        if !(0.25..=180.0).contains(&mins) || !(0..=60).contains(&inc) {
            return Err(oops("That time control is out of range."));
        }
        Ok(Some(TimeControl { base_ms: (mins * 60_000.0) as i64, inc_ms: inc * 1000 }))
    }
}

#[derive(Clone, Debug)]
pub struct Game {
    pub id: String,
    pub creator: i64,
    pub white: Option<i64>,
    pub black: Option<i64>,
    pub tc: Option<TimeControl>,
    pub status: Status,
    pub result: Option<String>,
    pub reason: Option<String>,
    pub white_ms: i64,
    pub black_ms: i64,
    pub turn_started_ms: Option<i64>,
    pub rematch_id: Option<String>,
    pub pos: Position,
    // Live only (not saved): open offers.
    pub draw_offer: Option<Side>,
    pub rematch_offer: Option<Side>,
    /// The computer's side and level, when one of the players is the computer.
    pub bot: Option<(Side, u8)>,
    /// Coaching for the person playing the computer: notes on their moves,
    /// hints, take-backs. No clock.
    pub coach: bool,
    /// The last hint asked for (live only).
    pub hint: Option<crate::coach::Hint>,
}

/// What a viewer can do changes what the browser shows, so each one gets
/// their own snapshot.
pub struct Names {
    pub white: Option<(String, bool)>,
    pub black: Option<(String, bool)>,
}

impl Game {
    pub fn new(creator: i64, side: Side, tc: Option<TimeControl>) -> Game {
        let base = tc.map(|t| t.base_ms).unwrap_or(0);
        Game {
            id: token(8),
            creator,
            white: (side == Side::White).then_some(creator),
            black: (side == Side::Black).then_some(creator),
            tc,
            status: Status::Waiting,
            result: None,
            reason: None,
            white_ms: base,
            black_ms: base,
            turn_started_ms: None,
            rematch_id: None,
            pos: Position::default(),
            draw_offer: None,
            rematch_offer: None,
            bot: None,
            coach: false,
            hint: None,
        }
    }

    pub fn side_of(&self, player: i64) -> Option<Side> {
        if self.white == Some(player) {
            Some(Side::White)
        } else if self.black == Some(player) {
            Some(Side::Black)
        } else {
            None
        }
    }

    pub fn player(&self, side: Side) -> Option<i64> {
        match side {
            Side::White => self.white,
            Side::Black => self.black,
        }
    }

    /// The side being coached: the person playing the computer.
    pub fn coached(&self) -> Option<Side> {
        self.bot.filter(|_| self.coach).map(|(s, _)| s.other())
    }

    /// In a coached game, takes back your last move (and the computer's
    /// answer, if it has answered). Also undoes a finished game's last move
    /// unless someone resigned.
    pub fn take_back(&mut self, player: i64) -> Result<()> {
        let side = self.side_of(player).ok_or_else(|| oops("You're watching this game."))?;
        if self.coached() != Some(side) {
            return Err(oops("Take-backs are for coached games."));
        }
        let undoable = matches!(self.status, Status::Active)
            || (self.status == Status::Over
                && self.rematch_id.is_none()
                && !matches!(self.reason.as_deref(), Some("resignation" | "aborted" | "timeout")));
        if !undoable {
            return Err(oops("This game is over."));
        }
        let mine = |ply: usize| ply.is_multiple_of(2) == (side == Side::White);
        let Some(keep) = (0..self.pos.moves.len()).rev().find(|&i| mine(i)) else {
            return Err(oops("There's nothing to take back."));
        };
        self.pos = Position::replay(&self.pos.moves[..keep])?;
        self.status = Status::Active;
        self.result = None;
        self.reason = None;
        self.draw_offer = None;
        self.rematch_offer = None;
        self.hint = None;
        Ok(())
    }

    fn clock_mut(&mut self, side: Side) -> &mut i64 {
        match side {
            Side::White => &mut self.white_ms,
            Side::Black => &mut self.black_ms,
        }
    }

    fn clock(&self, side: Side) -> i64 {
        match side {
            Side::White => self.white_ms,
            Side::Black => self.black_ms,
        }
    }

    /// Clocks run once each side has made a move.
    pub fn running(&self) -> Option<Side> {
        (self.status == Status::Active && self.tc.is_some() && self.pos.moves.len() >= 2 && self.turn_started_ms.is_some())
            .then(|| self.pos.turn())
    }

    /// Remaining time for `side` at `now`.
    pub fn remaining(&self, side: Side, now: i64) -> i64 {
        let base = self.clock(side);
        match (self.running(), self.turn_started_ms) {
            (Some(s), Some(t)) if s == side => (base - (now - t)).max(0),
            _ => base,
        }
    }

    /// When the running clock runs out, if one is running.
    pub fn flag_at(&self) -> Option<i64> {
        let side = self.running()?;
        Some(self.turn_started_ms? + self.clock(side))
    }

    fn finish(&mut self, result: &str, reason: &str) {
        self.status = Status::Over;
        self.result = Some(result.into());
        self.reason = Some(reason.into());
        self.draw_offer = None;
        // Clocks stop (the running side keeps the time it had at its turn's start).
        self.turn_started_ms = None;
    }

    fn win(&mut self, side: Side, reason: &str) {
        self.finish(if side == Side::White { "1-0" } else { "0-1" }, reason);
    }

    /// Ends the game if the side to move has run out of time. True if it did.
    pub fn check_flag(&mut self, now: i64) -> bool {
        let Some(side) = self.running() else { return false };
        if self.remaining(side, now) > 0 {
            return false;
        }
        *self.clock_mut(side) = 0;
        if self.pos.can_mate(side.other()) {
            self.win(side.other(), "timeout");
        } else {
            self.finish("1/2-1/2", "timeout vs insufficient material");
        }
        true
    }

    /// Takes the open seat.
    pub fn join(&mut self, player: i64) -> Result<Side> {
        if let Some(s) = self.side_of(player) {
            return Ok(s);
        }
        if self.status != Status::Waiting {
            return Err(oops("This game already has two players."));
        }
        let side = if self.white.is_none() { Side::White } else { Side::Black };
        match side {
            Side::White => self.white = Some(player),
            Side::Black => self.black = Some(player),
        }
        self.status = Status::Active;
        Ok(side)
    }

    pub fn play(&mut self, player: i64, uci: &str, now: i64) -> Result<()> {
        if self.check_flag(now) {
            return Err(oops("Time ran out."));
        }
        if self.status != Status::Active {
            return Err(oops(if self.status == Status::Waiting { "Waiting for an opponent." } else { "The game is over." }));
        }
        let side = self.side_of(player).ok_or_else(|| oops("You're watching this game."))?;
        if side != self.pos.turn() {
            return Err(oops("It's not your turn."));
        }
        let was_running = self.running().is_some();
        if was_running {
            let t = self.turn_started_ms.unwrap_or(now);
            let inc = self.tc.map(|t| t.inc_ms).unwrap_or(0);
            let left = self.clock(side) - (now - t);
            *self.clock_mut(side) = left.max(0) + inc;
        }
        self.pos.play(uci).map_err(|e| oops(e.to_string()))?;
        if self.pos.moves.len() >= 2 {
            self.turn_started_ms = Some(now);
        }
        self.draw_offer = None;
        match self.pos.ending() {
            Some(Ending::Checkmate(s)) => self.win(s, "checkmate"),
            Some(Ending::Stalemate) => self.finish("1/2-1/2", "stalemate"),
            Some(Ending::Repetition) => self.finish("1/2-1/2", "repetition"),
            Some(Ending::FiftyMoves) => self.finish("1/2-1/2", "fifty-move rule"),
            Some(Ending::Material) => self.finish("1/2-1/2", "insufficient material"),
            None => {}
        }
        Ok(())
    }

    pub fn resign(&mut self, player: i64, now: i64) -> Result<()> {
        self.check_flag(now);
        let side = self.side_of(player).ok_or_else(|| oops("You're watching this game."))?;
        if self.status != Status::Active {
            return Err(oops("The game isn't on."));
        }
        if self.pos.moves.len() < 2 {
            return self.abort(player);
        }
        self.win(side.other(), "resignation");
        Ok(())
    }

    /// Before both sides have moved, either player (or the creator of a
    /// waiting game) can call it off without a result.
    pub fn abort(&mut self, player: i64) -> Result<()> {
        if self.side_of(player).is_none() {
            return Err(oops("You're watching this game."));
        }
        if self.status == Status::Over || self.pos.moves.len() >= 2 {
            return Err(oops("It's too late to abort."));
        }
        self.finish("*", "aborted");
        Ok(())
    }

    /// Offers a draw, or accepts the other side's offer.
    pub fn offer_draw(&mut self, player: i64, now: i64) -> Result<()> {
        self.check_flag(now);
        let side = self.side_of(player).ok_or_else(|| oops("You're watching this game."))?;
        if self.status != Status::Active {
            return Err(oops("The game isn't on."));
        }
        match self.draw_offer {
            Some(s) if s != side => self.finish("1/2-1/2", "agreement"),
            _ => self.draw_offer = Some(side),
        }
        Ok(())
    }

    pub fn decline_draw(&mut self, player: i64) -> Result<()> {
        let side = self.side_of(player).ok_or_else(|| oops("You're watching this game."))?;
        if self.draw_offer == Some(side.other()) {
            self.draw_offer = None;
        }
        Ok(())
    }

    /// Asks for a rematch. When both have asked, returns the new game
    /// (colours swapped, same clock).
    pub fn rematch(&mut self, player: i64) -> Result<Option<Game>> {
        let side = self.side_of(player).ok_or_else(|| oops("You're watching this game."))?;
        if self.status != Status::Over {
            return Err(oops("Finish this game first."));
        }
        if self.rematch_id.is_some() {
            return Ok(None);
        }
        let (Some(w), Some(b)) = (self.white, self.black) else {
            return Err(oops("There's no one to play."));
        };
        match self.rematch_offer {
            Some(s) if s != side => {
                let mut g = Game::new(b, Side::White, self.tc);
                g.black = Some(w);
                g.status = Status::Active;
                g.bot = self.bot.map(|(s, l)| (s.other(), l));
                g.coach = self.coach;
                self.rematch_id = Some(g.id.clone());
                self.rematch_offer = None;
                Ok(Some(g))
            }
            _ => {
                self.rematch_offer = Some(side);
                Ok(None)
            }
        }
    }

    /// The snapshot for one viewer (None = not signed in at all).
    pub fn view(&self, viewer: Option<i64>, names: &Names, online: &dyn Fn(i64) -> bool, now: i64) -> Value {
        let you = viewer.and_then(|v| self.side_of(v));
        let seat = |side: Side, n: &Option<(String, bool)>| -> Value {
            match (self.player(side), n) {
                (Some(id), Some((name, claimed))) => {
                    let bot = self.bot.is_some_and(|(s, _)| s == side);
                    json!({"name": name, "claimed": claimed, "online": bot || online(id), "bot": bot})
                }
                _ => Value::Null,
            }
        };
        let last = self.pos.moves.last().map(|m| json!([&m[0..2], &m[2..4]]));
        let coached = viewer.is_some() && you.is_some() && you == self.coached();
        let hint = self.hint.as_ref().filter(|h| coached && h.ply == self.pos.moves.len() && self.status == Status::Active);
        let legal = if self.status == Status::Active && you == Some(self.pos.turn()) { self.pos.legal_moves() } else { vec![] };
        json!({
            "id": self.id,
            "status": self.status.name(),
            "white": seat(Side::White, &names.white),
            "black": seat(Side::Black, &names.black),
            "you": you.map(Side::name),
            "creator": viewer == Some(self.creator),
            "moves": self.pos.moves,
            "sans": self.pos.sans,
            "boards": self.pos.boards,
            "turn": self.pos.turn().name(),
            "legal": legal,
            "check": self.pos.check(),
            "lastMove": last,
            "result": self.result,
            "reason": self.reason,
            "clock": self.tc.map(|tc| json!({
                "base": tc.base_ms,
                "inc": tc.inc_ms,
                "white": self.remaining(Side::White, now),
                "black": self.remaining(Side::Black, now),
                "running": self.running().map(Side::name),
            })),
            "drawOffer": self.draw_offer.map(Side::name),
            "rematchOffer": self.rematch_offer.map(Side::name),
            "rematchId": self.rematch_id,
            "coach": self.coach,
            "coached": coached,
            "hint": hint.map(|h| h.json()),
        })
    }

    // ------------------------------------------------------------ storage

    pub fn save(&self, conn: &Connection) -> Result<()> {
        let now = now();
        let ended = (self.status == Status::Over).then(|| now.clone());
        conn.execute(
            "INSERT INTO games (id, creator_id, white_id, black_id, base_ms, inc_ms, moves, status, result, reason,
                                white_ms, black_ms, turn_started_ms, rematch_id, created_at, updated_at, ended_at, coach)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15, ?16, ?17)
             ON CONFLICT(id) DO UPDATE SET
               white_id = excluded.white_id, black_id = excluded.black_id, moves = excluded.moves,
               status = excluded.status, result = excluded.result, reason = excluded.reason,
               white_ms = excluded.white_ms, black_ms = excluded.black_ms,
               turn_started_ms = excluded.turn_started_ms, rematch_id = excluded.rematch_id,
               updated_at = excluded.updated_at,
               ended_at = CASE WHEN excluded.status = 'over' THEN COALESCE(games.ended_at, excluded.ended_at) END",
            params![
                self.id,
                self.creator,
                self.white,
                self.black,
                self.tc.map(|t| t.base_ms),
                self.tc.map(|t| t.inc_ms).unwrap_or(0),
                self.pos.moves.join(" "),
                self.status.name(),
                self.result,
                self.reason,
                self.white_ms,
                self.black_ms,
                self.turn_started_ms,
                self.rematch_id,
                now,
                ended,
                self.coach,
            ],
        )?;
        Ok(())
    }

    pub fn load(conn: &Connection, id: &str) -> Result<Option<Game>> {
        let row = conn
            .query_row(
                "SELECT id, creator_id, white_id, black_id, base_ms, inc_ms, moves, status, result, reason,
                        white_ms, black_ms, turn_started_ms, rematch_id, coach FROM games WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        (r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Option<i64>>(3)?),
                        (r.get::<_, Option<i64>>(4)?, r.get::<_, i64>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?),
                        (r.get::<_, Option<String>>(8)?, r.get::<_, Option<String>>(9)?),
                        (r.get::<_, Option<i64>>(10)?, r.get::<_, Option<i64>>(11)?, r.get::<_, Option<i64>>(12)?, r.get::<_, Option<String>>(13)?),
                        r.get::<_, bool>(14)?,
                    ))
                },
            )
            .optional()?;
        let Some(((id, creator, white, black), (base, inc, moves, status), (result, reason), (wms, bms, started, rematch_id), coach)) = row else {
            return Ok(None);
        };
        let moves: Vec<String> = moves.split_whitespace().map(String::from).collect();
        let mut bot = None;
        for (side, id) in [(Side::White, white), (Side::Black, black)] {
            if let Some(level) = id.map(|id| crate::players::bot_level(conn, id)).transpose()?.flatten() {
                bot = Some((side, level));
            }
        }
        Ok(Some(Game {
            id,
            creator,
            white,
            black,
            tc: base.map(|b| TimeControl { base_ms: b, inc_ms: inc }),
            status: Status::parse(&status),
            result,
            reason,
            white_ms: wms.unwrap_or(0),
            black_ms: bms.unwrap_or(0),
            turn_started_ms: started,
            rematch_id,
            pos: Position::replay(&moves)?,
            draw_offer: None,
            rematch_offer: None,
            bot,
            coach,
            hint: None,
        }))
    }
}

pub fn pick_side(choice: &str) -> Side {
    match Side::parse(choice) {
        Some(s) => s,
        None if random_u32().is_multiple_of(2) => Side::White,
        None => Side::Black,
    }
}

/// A player's games, newest first, as the home page lists them.
pub fn list_for(conn: &Connection, player: i64, limit: i64) -> Result<Vec<Value>> {
    let mut st = conn.prepare(
        "SELECT g.id, g.status, g.result, g.reason, g.base_ms, g.inc_ms, g.moves, g.updated_at,
                g.white_id, w.name, g.black_id, b.name
         FROM games g
         LEFT JOIN players w ON w.id = g.white_id
         LEFT JOIN players b ON b.id = g.black_id
         WHERE (g.white_id = ?1 OR g.black_id = ?1) AND NOT (g.status = 'over' AND g.result = '*')
         ORDER BY CASE g.status WHEN 'active' THEN 0 WHEN 'waiting' THEN 1 ELSE 2 END, g.updated_at DESC
         LIMIT ?2",
    )?;
    let rows = st.query_map(params![player, limit], |r| {
        let white_id: Option<i64> = r.get(8)?;
        let moves: String = r.get(6)?;
        let list: Vec<String> = moves.split_whitespace().map(String::from).collect();
        let plies = list.len();
        let board = Position::replay(&list).ok().and_then(|p| p.boards.last().cloned()).unwrap_or_default();
        let you = if white_id == Some(player) { "white" } else { "black" };
        let (base, inc): (Option<i64>, i64) = (r.get(4)?, r.get(5)?);
        Ok(json!({
            "id": r.get::<_, String>(0)?,
            "status": r.get::<_, String>(1)?,
            "result": r.get::<_, Option<String>>(2)?,
            "reason": r.get::<_, Option<String>>(3)?,
            "clock": base.map(|b| json!({"base": b, "inc": inc})),
            "plies": plies,
            "board": board,
            "turn": if plies.is_multiple_of(2) { "white" } else { "black" },
            "updatedAt": r.get::<_, String>(7)?,
            "white": r.get::<_, Option<String>>(9)?,
            "black": r.get::<_, Option<String>>(11)?,
            "you": you,
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn active(tc: Option<TimeControl>) -> Game {
        let mut g = Game::new(1, Side::White, tc);
        g.join(2).unwrap();
        g
    }

    #[test]
    fn join_and_turns() {
        let mut g = Game::new(1, Side::Black, None);
        assert_eq!(g.status, Status::Waiting);
        assert!(g.play(1, "e7e5", 0).is_err());
        assert_eq!(g.join(2).unwrap(), Side::White);
        assert_eq!(g.join(1).unwrap(), Side::Black);
        assert!(g.join(3).is_err());
        assert!(g.play(1, "e7e5", 0).is_err(), "black can't go first");
        assert!(g.play(3, "e2e4", 0).is_err(), "spectators can't move");
        g.play(2, "e2e4", 0).unwrap();
        g.play(1, "e7e5", 0).unwrap();
        assert_eq!(g.pos.moves.len(), 2);
    }

    #[test]
    fn clocks_start_after_both_move_and_flag() {
        let tc = TimeControl::parse("1+2").unwrap();
        let mut g = active(tc);
        g.play(1, "e2e4", 1_000).unwrap();
        assert!(g.running().is_none());
        g.play(2, "e7e5", 50_000).unwrap();
        assert_eq!(g.running(), Some(Side::White));
        assert_eq!(g.black_ms, 60_000, "no time used before the clocks start");
        g.play(1, "g1f3", 60_000).unwrap();
        assert_eq!(g.white_ms, 60_000 - 10_000 + 2_000);
        assert_eq!(g.remaining(Side::Black, 70_000), 50_000);
        assert_eq!(g.flag_at(), Some(120_000));
        assert!(!g.check_flag(119_999));
        assert!(g.check_flag(120_000));
        assert_eq!(g.result.as_deref(), Some("1-0"));
        assert_eq!(g.reason.as_deref(), Some("timeout"));
    }

    #[test]
    fn resign_draw_abort_rematch() {
        let mut g = active(None);
        g.abort(2).unwrap();
        assert_eq!(g.result.as_deref(), Some("*"));

        let mut g = active(None);
        g.play(1, "e2e4", 0).unwrap();
        g.play(2, "e7e5", 0).unwrap();
        assert!(g.abort(1).is_err());
        g.offer_draw(1, 0).unwrap();
        assert_eq!(g.draw_offer, Some(Side::White));
        g.offer_draw(1, 0).unwrap();
        assert_eq!(g.status, Status::Active, "offering twice isn't accepting");
        g.offer_draw(2, 0).unwrap();
        assert_eq!(g.result.as_deref(), Some("1/2-1/2"));

        assert!(g.rematch(1).unwrap().is_none());
        let r = g.rematch(2).unwrap().unwrap();
        assert_eq!((r.white, r.black), (Some(2), Some(1)));
        assert_eq!(g.rematch_id.as_deref(), Some(r.id.as_str()));

        let mut g = active(None);
        g.play(1, "e2e4", 0).unwrap();
        g.play(2, "e7e5", 0).unwrap();
        g.resign(1, 0).unwrap();
        assert_eq!(g.result.as_deref(), Some("0-1"));
    }

    #[test]
    fn save_and_load() {
        let db = crate::db::Db::temp();
        let conn = db.write();
        let (a, _) = crate::players::create_guest(&conn).unwrap();
        let (b, _) = crate::players::create_guest(&conn).unwrap();
        let mut g = Game::new(a.id, Side::White, TimeControl::parse("3+2").unwrap());
        g.join(b.id).unwrap();
        g.play(a.id, "e2e4", 0).unwrap();
        g.save(&conn).unwrap();
        let back = Game::load(&conn, &g.id).unwrap().unwrap();
        assert_eq!(back.pos.moves, vec!["e2e4"]);
        assert_eq!(back.tc, g.tc);
        assert_eq!(back.status, Status::Active);
        let list = list_for(&conn, b.id, 10).unwrap();
        assert_eq!(list[0]["you"], "black");
        assert_eq!(list[0]["plies"], 1);
    }

    #[test]
    fn time_controls() {
        assert_eq!(TimeControl::parse("none").unwrap(), None);
        assert_eq!(TimeControl::parse("10+5").unwrap(), Some(TimeControl { base_ms: 600_000, inc_ms: 5_000 }));
        assert_eq!(TimeControl::parse("0.5+0").unwrap().unwrap().base_ms, 30_000);
        assert!(TimeControl::parse("999+0").is_err());
        assert!(TimeControl::parse("x").is_err());
    }
}

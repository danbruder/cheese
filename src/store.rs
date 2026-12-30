//! Saving and loading games and coach notes (SQLite). Kept apart from the
//! rules in `game.rs` and `coach.rs`, which also build for the browser
//! (`local/`) where there is no database.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::chess::{Position, Side};
use crate::coach::Note;
use crate::db::now;
use crate::game::{Game, Status, TimeControl};

impl Game {
    pub fn save(&self, conn: &Connection) -> Result<()> {
        let now = now();
        let ended = (self.status == Status::Over).then(|| now.clone());
        conn.execute(
            "INSERT INTO games (id, creator_id, white_id, black_id, base_ms, inc_ms, moves, status, result, reason,
                                white_ms, black_ms, turn_started_ms, rematch_id, created_at, updated_at, ended_at, coach, call_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?15, ?16, ?17, ?18)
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
                self.call_id,
            ],
        )?;
        Ok(())
    }

    pub fn load(conn: &Connection, id: &str) -> Result<Option<Game>> {
        let row = conn
            .query_row(
                "SELECT id, creator_id, white_id, black_id, base_ms, inc_ms, moves, status, result, reason,
                        white_ms, black_ms, turn_started_ms, rematch_id, coach, call_id FROM games WHERE id = ?1",
                [id],
                |r| {
                    Ok((
                        (r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Option<i64>>(3)?),
                        (r.get::<_, Option<i64>>(4)?, r.get::<_, i64>(5)?, r.get::<_, String>(6)?, r.get::<_, String>(7)?),
                        (r.get::<_, Option<String>>(8)?, r.get::<_, Option<String>>(9)?),
                        (r.get::<_, Option<i64>>(10)?, r.get::<_, Option<i64>>(11)?, r.get::<_, Option<i64>>(12)?, r.get::<_, Option<String>>(13)?),
                        (r.get::<_, bool>(14)?, r.get::<_, Option<String>>(15)?),
                    ))
                },
            )
            .optional()?;
        let Some(((id, creator, white, black), (base, inc, moves, status), (result, reason), (wms, bms, started, rematch_id), (coach, call_id))) = row else {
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
            call_id,
            pos: Position::replay(&moves)?,
            draw_offer: None,
            rematch_offer: None,
            bot,
            coach,
            hint: None,
            ranks: None,
        }))
    }
}

/// How many games `list_for` has for a player in all.
pub fn count_for(conn: &Connection, player: i64) -> Result<i64> {
    Ok(conn.query_row(
        "SELECT count(*) FROM games g
         WHERE (g.white_id = ?1 OR g.black_id = ?1) AND NOT (g.status = 'over' AND g.result = '*')",
        [player],
        |r| r.get(0),
    )?)
}

/// A player's games, newest first, as the home page lists them, from `offset` on.
pub fn list_for(conn: &Connection, player: i64, limit: i64, offset: i64) -> Result<Vec<Value>> {
    let mut st = conn.prepare(
        "SELECT g.id, g.status, g.result, g.reason, g.base_ms, g.inc_ms, g.moves, g.updated_at,
                g.white_id, w.name, g.black_id, b.name
         FROM games g
         LEFT JOIN players w ON w.id = g.white_id
         LEFT JOIN players b ON b.id = g.black_id
         WHERE (g.white_id = ?1 OR g.black_id = ?1) AND NOT (g.status = 'over' AND g.result = '*')
         ORDER BY CASE g.status WHEN 'active' THEN 0 WHEN 'waiting' THEN 1 ELSE 2 END, g.updated_at DESC, g.id
         LIMIT ?2 OFFSET ?3",
    )?;
    let rows = st.query_map(params![player, limit, offset], |r| {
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

// ------------------------------------------------------------ coach notes


pub fn save_note(conn: &Connection, game: &str, note: &Note) -> Result<()> {
    save_note_json(conn, game, &note.json())
}

/// A note as JSON (`Note::json`), e.g. one made offline.
pub fn save_note_json(conn: &Connection, game: &str, note: &Value) -> Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO coach_notes (game_id, ply, note) VALUES (?1, ?2, ?3)",
        params![game, note["ply"].as_i64().unwrap_or(0), note.to_string()],
    )?;
    Ok(())
}

/// Forgets notes on moves that were taken back.
pub fn forget_notes_after(conn: &Connection, game: &str, plies: usize) -> Result<()> {
    conn.execute("DELETE FROM coach_notes WHERE game_id = ?1 AND ply > ?2", params![game, plies as i64])?;
    Ok(())
}

pub fn notes(conn: &Connection, game: &str) -> Result<Vec<Value>> {
    let mut st = conn.prepare("SELECT note FROM coach_notes WHERE game_id = ?1 ORDER BY ply")?;
    let rows = st.query_map([game], |r| r.get::<_, String>(0))?;
    Ok(rows.filter_map(|r| r.ok()).filter_map(|s| serde_json::from_str(&s).ok()).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let list = list_for(&conn, b.id, 10, 0).unwrap();
        assert_eq!(list[0]["you"], "black");
        assert_eq!(list[0]["plies"], 1);
    }

    #[test]
    fn lists_games_in_parts() {
        let db = crate::db::Db::temp();
        let conn = db.write();
        let (a, _) = crate::players::create_guest(&conn).unwrap();
        let (b, _) = crate::players::create_guest(&conn).unwrap();
        for _ in 0..5 {
            Game::new(a.id, Side::White, TimeControl::parse("3+2").unwrap()).save(&conn).unwrap();
        }
        let mut ids: Vec<String> = vec![];
        for offset in [0, 2, 4] {
            let part = list_for(&conn, a.id, 2, offset).unwrap();
            ids.extend(part.iter().map(|g| g["id"].as_str().unwrap().to_string()));
        }
        assert_eq!(ids.len(), 5);
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), 5);
        assert_eq!(count_for(&conn, a.id).unwrap(), 5);
        assert_eq!(count_for(&conn, b.id).unwrap(), 0);
    }
}

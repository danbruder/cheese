//! Game chat: the two players and anyone watching can talk.

use anyhow::Result;
use rusqlite::{params, Connection};
use serde_json::{json, Value};

use crate::db::now;
use crate::util::oops;

pub const MAX_CHARS: usize = 300;
/// How many recent messages a snapshot carries.
const SHOWN: i64 = 200;

pub fn clean(text: &str) -> Result<String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(oops("Type a message first."));
    }
    if text.chars().count() > MAX_CHARS {
        return Err(oops(format!("Keep messages under {MAX_CHARS} characters.")));
    }
    Ok(text.to_string())
}

/// `key` is the page's own id for the message: the same one again (the page
/// didn't hear that it got here) changes nothing.
pub fn post(conn: &Connection, game: &str, player: i64, text: &str, key: Option<&str>) -> Result<()> {
    let body = clean(text)?;
    conn.execute(
        "INSERT INTO chat_messages (game_id, player_id, body, created_at, key) VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT DO NOTHING",
        params![game, player, body, now(), key],
    )?;
    Ok(())
}

/// The latest messages, oldest first, for one viewer (`mine` marks theirs).
/// `side` says which colour wrote it, from the seats passed in.
pub fn recent(conn: &Connection, game: &str, viewer: Option<i64>, white: Option<i64>, black: Option<i64>) -> Result<Vec<Value>> {
    let mut st = conn.prepare(
        "SELECT * FROM (
           SELECT m.id, m.player_id, p.name, m.body, m.created_at
           FROM chat_messages m JOIN players p ON p.id = m.player_id
           WHERE m.game_id = ?1 ORDER BY m.id DESC LIMIT ?2
         ) ORDER BY id",
    )?;
    let rows = st.query_map(params![game, SHOWN], |r| {
        let pid: i64 = r.get(1)?;
        let side = if Some(pid) == white {
            Some("white")
        } else if Some(pid) == black {
            Some("black")
        } else {
            None
        };
        Ok(json!({
            "id": r.get::<_, i64>(0)?,
            "name": r.get::<_, String>(2)?,
            "text": r.get::<_, String>(3)?,
            "at": r.get::<_, String>(4)?,
            "side": side,
            "mine": Some(pid) == viewer,
        }))
    })?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_round_trip() {
        let db = crate::db::Db::temp();
        let conn = db.write();
        let (a, _) = crate::players::create_guest(&conn).unwrap();
        let (b, _) = crate::players::create_guest(&conn).unwrap();
        let mut g = crate::game::Game::new(a.id, crate::chess::Side::White, None);
        g.join(b.id).unwrap();
        g.save(&conn).unwrap();
        assert!(post(&conn, &g.id, a.id, "   ", None).is_err());
        assert!(post(&conn, &g.id, a.id, &"x".repeat(301), None).is_err());
        post(&conn, &g.id, a.id, " good luck! ", None).unwrap();
        post(&conn, &g.id, b.id, "you too", None).unwrap();
        let msgs = recent(&conn, &g.id, Some(b.id), g.white, g.black).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0]["text"], "good luck!");
        assert_eq!(msgs[0]["side"], "white");
        assert_eq!(msgs[0]["mine"], false);
        assert_eq!(msgs[1]["mine"], true);
    }
}

//! Friends, and inviting them to a game. Names aren't unique here and
//! nobody has to sign up, so there's no adding by name: you become friends
//! through your friend link (`/f/{code}`), or by asking someone you've
//! played. An invite is a waiting game with `invited_id` set.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};

use crate::db::now;
use crate::util::{oops, token};

#[derive(Debug, PartialEq)]
pub struct Friend {
    pub id: i64,
    pub name: String,
    /// "friend", "incoming" (they asked you) or "outgoing" (you asked them).
    pub status: &'static str,
}

fn status(accepted: bool, asked_by_me: bool) -> &'static str {
    match (accepted, asked_by_me) {
        (true, _) => "friend",
        (false, true) => "outgoing",
        (false, false) => "incoming",
    }
}

pub fn list(conn: &Connection, me: i64) -> Result<Vec<Friend>> {
    let mut st = conn.prepare(
        "SELECT p.id, p.name, f.accepted, f.a = ?1 FROM friends f
         JOIN players p ON p.id = CASE WHEN f.a = ?1 THEN f.b ELSE f.a END
         WHERE f.a = ?1 OR f.b = ?1
         ORDER BY p.name COLLATE NOCASE, p.id",
    )?;
    let rows = st.query_map([me], |r| Ok(Friend { id: r.get(0)?, name: r.get(1)?, status: status(r.get(2)?, r.get(3)?) }))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// How `me` stands with `them`: a `Friend::status`, or "none".
pub fn between(conn: &Connection, me: i64, them: i64) -> Result<&'static str> {
    let row = conn
        .query_row("SELECT accepted, a = ?1 FROM friends WHERE (a = ?1 AND b = ?2) OR (a = ?2 AND b = ?1)", [me, them], |r| {
            Ok(status(r.get(0)?, r.get(1)?))
        })
        .optional()?;
    Ok(row.unwrap_or("none"))
}

/// Asks someone to be friends, or accepts if they already asked you.
pub fn ask(conn: &Connection, me: i64, them: i64) -> Result<()> {
    if between(conn, me, them)? == "none" {
        conn.execute("INSERT INTO friends (a, b, created_at) VALUES (?1, ?2, ?3)", params![me, them, now()])?;
        return Ok(());
    }
    conn.execute("UPDATE friends SET accepted = 1 WHERE a = ?1 AND b = ?2", [them, me])?;
    Ok(())
}

pub fn accept(conn: &Connection, me: i64, them: i64) -> Result<()> {
    if conn.execute("UPDATE friends SET accepted = 1 WHERE a = ?1 AND b = ?2", [them, me])? == 0 {
        return Err(oops("That request has gone."));
    }
    Ok(())
}

/// Friends straight away: whoever has your link, you gave it to.
fn befriend(conn: &Connection, me: i64, them: i64) -> Result<()> {
    ask(conn, me, them)?;
    conn.execute("UPDATE friends SET accepted = 1 WHERE (a = ?1 AND b = ?2) OR (a = ?2 AND b = ?1)", [me, them])?;
    Ok(())
}

/// Unfriend, turn down a request, or take one back.
pub fn remove(conn: &Connection, me: i64, them: i64) -> Result<()> {
    conn.execute("DELETE FROM friends WHERE (a = ?1 AND b = ?2) OR (a = ?2 AND b = ?1)", [me, them])?;
    Ok(())
}

/// The secret in your friend link.
pub fn code(conn: &Connection, me: i64) -> Result<String> {
    let have: Option<String> = conn.query_row("SELECT friend_code FROM players WHERE id = ?1", [me], |r| r.get(0))?;
    if let Some(c) = have {
        return Ok(c);
    }
    let c = token(12);
    conn.execute("UPDATE players SET friend_code = ?1 WHERE id = ?2", params![c, me])?;
    Ok(c)
}

/// Whose friend link this is. A guest's link still works after they signed
/// in to an account.
pub fn by_code(conn: &Connection, code: &str) -> Result<Option<(i64, String)>> {
    Ok(conn
        .query_row(
            "SELECT q.id, q.name FROM players p JOIN players q ON q.id = COALESCE(p.merged_into, p.id) WHERE p.friend_code = ?1",
            [code],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Takes up someone's friend link. Returns who you're now friends with.
pub fn add_by_code(conn: &Connection, me: i64, code: &str) -> Result<i64> {
    let (them, _) = by_code(conn, code)?.ok_or_else(|| oops("That friend link doesn't work. Ask for a new one."))?;
    if them == me {
        return Err(oops("That's your own link. Send it to a friend."));
    }
    befriend(conn, me, them)?;
    Ok(them)
}

/// People you've played lately who aren't friends yet: their name and the
/// game (which is how you ask them).
pub fn played(conn: &Connection, me: i64, limit: i64) -> Result<Vec<(String, String)>> {
    let mut st = conn.prepare(
        "SELECT g.id, p.name, max(g.updated_at) AS at
         FROM games g JOIN players p ON p.id = CASE WHEN g.white_id = ?1 THEN g.black_id ELSE g.white_id END
         WHERE (g.white_id = ?1 OR g.black_id = ?1) AND g.moves != '' AND p.id != ?1 AND p.bot IS NULL
           AND NOT EXISTS (SELECT 1 FROM friends f WHERE (f.a = ?1 AND f.b = p.id) OR (f.a = p.id AND f.b = ?1))
         GROUP BY p.id ORDER BY at DESC LIMIT ?2",
    )?;
    let rows = st.query_map([me, limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// A guest signed in to an account: their friendships move too.
pub fn merge(conn: &Connection, guest: i64, into: i64) -> Result<()> {
    let theirs = list(conn, guest)?;
    conn.execute("DELETE FROM friends WHERE a = ?1 OR b = ?1", [guest])?;
    for f in theirs.iter().filter(|f| f.id != into) {
        match f.status {
            "friend" => befriend(conn, into, f.id)?,
            "outgoing" => ask(conn, into, f.id)?,
            _ => ask(conn, f.id, into)?,
        }
    }
    conn.execute("UPDATE games SET invited_id = ?2 WHERE invited_id = ?1", [guest, into])?;
    Ok(())
}

// ------------------------------------------------------------ invites

/// An unanswered invite to a game.
pub struct Invite {
    pub game: String,
    pub from: i64,
    pub name: String,
    pub clock: Option<(i64, i64)>,
    /// The side left for you.
    pub you: &'static str,
}

pub fn invite(conn: &Connection, game: &str, them: i64) -> Result<()> {
    conn.execute("UPDATE games SET invited_id = ?2 WHERE id = ?1", params![game, them])?;
    Ok(())
}

pub fn decline(conn: &Connection, game: &str) -> Result<()> {
    conn.execute("UPDATE games SET invite_declined = 1 WHERE id = ?1", [game])?;
    Ok(())
}

/// Games friends are waiting for you to join.
pub fn invites(conn: &Connection, me: i64) -> Result<Vec<Invite>> {
    let mut st = conn.prepare(
        "SELECT g.id, p.id, p.name, g.base_ms, g.inc_ms, g.white_id IS NULL
         FROM games g JOIN players p ON p.id = g.creator_id
         WHERE g.invited_id = ?1 AND g.status = 'waiting' AND EXISTS (SELECT 1 FROM friends f
           WHERE f.accepted = 1 AND ((f.a = ?1 AND f.b = p.id) OR (f.a = p.id AND f.b = ?1)))
         ORDER BY g.created_at DESC",
    )?;
    let rows = st.query_map([me], |r| {
        let base: Option<i64> = r.get(3)?;
        let inc: i64 = r.get(4)?;
        Ok(Invite {
            game: r.get(0)?,
            from: r.get(1)?,
            name: r.get(2)?,
            clock: base.map(|b| (b, inc)),
            you: if r.get(5)? { "white" } else { "black" },
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Who a game was made for, and whether they said not now.
pub fn invited(conn: &Connection, game: &str) -> Result<Option<(String, bool)>> {
    Ok(conn
        .query_row("SELECT p.name, g.invite_declined FROM games g JOIN players p ON p.id = g.invited_id WHERE g.id = ?1", [game], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::players::create_guest;

    #[test]
    fn ask_accept_and_remove() {
        let db = Db::temp();
        let c = db.write();
        let [a, b] = [0, 1].map(|_| create_guest(&c).unwrap().0.id);
        ask(&c, a, b).unwrap();
        ask(&c, a, b).unwrap();
        assert_eq!(between(&c, a, b).unwrap(), "outgoing");
        assert_eq!(list(&c, b).unwrap()[0].status, "incoming");
        assert!(accept(&c, a, b).is_err(), "you can't accept your own request");
        accept(&c, b, a).unwrap();
        assert_eq!(between(&c, a, b).unwrap(), "friend");
        ask(&c, b, a).unwrap();
        assert_eq!(list(&c, a).unwrap().len(), 1);
        remove(&c, a, b).unwrap();
        assert!(list(&c, b).unwrap().is_empty());
        // Asking someone who asked you is accepting.
        ask(&c, b, a).unwrap();
        ask(&c, a, b).unwrap();
        assert_eq!(between(&c, a, b).unwrap(), "friend");
    }

    #[test]
    fn people_you_played() {
        let db = Db::temp();
        let c = db.write();
        let [a, b, x] = [0; 3].map(|_| create_guest(&c).unwrap().0.id);
        let bot = crate::players::bot(&c, 1).unwrap();
        for (id, white, black, moves) in [("g1", a, b, "e2e4"), ("g2", b, a, "d2d4"), ("g3", a, x, ""), ("g4", a, bot, "e2e4")] {
            c.execute(
                "INSERT INTO games (id, creator_id, white_id, black_id, moves, status, created_at, updated_at) VALUES (?1, ?2, ?2, ?3, ?4, 'over', ?1, ?1)",
                params![id, white, black, moves],
            )
            .unwrap();
        }
        let names: Vec<String> = played(&c, a, 4).unwrap().into_iter().map(|p| p.0).collect();
        assert_eq!(names, ["g2"], "each person once, no computers, nobody who never moved");
        ask(&c, b, a).unwrap();
        assert!(played(&c, a, 4).unwrap().is_empty());
    }

    #[test]
    fn links_and_merging() {
        let db = Db::temp();
        let c = db.write();
        let [acct, guest, x, y] = [0; 4].map(|_| create_guest(&c).unwrap().0.id);
        let link = code(&c, guest).unwrap();
        assert_eq!(code(&c, guest).unwrap(), link);
        assert!(add_by_code(&c, guest, &link).is_err(), "your own");
        assert!(add_by_code(&c, x, "nope").is_err());
        assert_eq!(add_by_code(&c, x, &link).unwrap(), guest);
        assert_eq!(between(&c, guest, x).unwrap(), "friend");

        // The account had only asked x, and was friends with the guest.
        ask(&c, acct, x).unwrap();
        befriend(&c, acct, guest).unwrap();
        ask(&c, y, guest).unwrap();
        merge(&c, guest, acct).unwrap();
        c.execute("UPDATE players SET merged_into = ?2 WHERE id = ?1", [guest, acct]).unwrap();
        assert!(list(&c, guest).unwrap().is_empty());
        assert_eq!(between(&c, acct, x).unwrap(), "friend");
        assert_eq!(between(&c, acct, y).unwrap(), "incoming");
        assert_eq!(list(&c, acct).unwrap().len(), 2);
        assert_eq!(add_by_code(&c, y, &link).unwrap(), acct, "the old link finds the account");
    }
}

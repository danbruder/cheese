//! Players. Everyone is a player from their first visit: a long-lived
//! cookie names a session row, which names a player. Claiming adds an email
//! and password to that same player, so nothing moves. Signing in on another
//! browser points that browser's session at the account and moves the
//! guest's games over.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use crate::db::now;
use crate::util::{oops, random_u32, sha256, token};

#[derive(Clone, Debug, Serialize)]
pub struct Player {
    pub id: i64,
    pub name: String,
    pub email: Option<String>,
}

impl Player {
    pub fn claimed(&self) -> bool {
        self.email.is_some()
    }
}

const CHEESES: &[&str] = &[
    "Brie", "Gouda", "Feta", "Cheddar", "Gruyère", "Manchego", "Halloumi", "Comté", "Edam", "Havarti", "Stilton",
    "Camembert", "Pecorino", "Asiago", "Fontina", "Emmental", "Burrata", "Raclette", "Roquefort", "Taleggio",
];
const PIECES: &[&str] = &["Knight", "Bishop", "Rook", "Pawn", "Queen", "King", "Gambit", "Fork", "Castle", "Endgame"];

pub fn suggested_name() -> String {
    let r = random_u32() as usize;
    format!("{} {}", CHEESES[r % CHEESES.len()], PIECES[(r / CHEESES.len()) % PIECES.len()])
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Player> {
    Ok(Player { id: r.get(0)?, name: r.get(1)?, email: r.get(2)? })
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Player>> {
    Ok(conn.query_row("SELECT id, name, email FROM players WHERE id = ?1", [id], row).optional()?)
}

pub fn by_token(conn: &Connection, token: &str) -> Result<Option<Player>> {
    Ok(conn
        .query_row(
            "SELECT p.id, p.name, p.email FROM sessions s JOIN players p ON p.id = s.player_id WHERE s.token_hash = ?1",
            [sha256(token)],
            row,
        )
        .optional()?)
}

pub fn new_session(conn: &Connection, player_id: i64) -> Result<String> {
    let t = token(40);
    conn.execute("INSERT INTO sessions (token_hash, player_id, created_at) VALUES (?1, ?2, ?3)", params![sha256(&t), player_id, now()])?;
    Ok(t)
}

/// The computer player for `level`, made the first time it's needed.
pub fn bot(conn: &Connection, level: u8) -> Result<i64> {
    let found: Option<i64> = conn.query_row("SELECT id FROM players WHERE bot = ?1", [level], |r| r.get(0)).optional()?;
    if let Some(id) = found {
        return Ok(id);
    }
    let now = now();
    conn.execute(
        "INSERT INTO players (name, bot, created_at, seen_at) VALUES (?1, ?2, ?3, ?3)",
        params![crate::engine::level_name(level), level, now],
    )?;
    Ok(conn.last_insert_rowid())
}

/// The level of each of these players that is a computer.
pub fn bot_level(conn: &Connection, id: i64) -> Result<Option<u8>> {
    Ok(conn.query_row("SELECT bot FROM players WHERE id = ?1", [id], |r| r.get::<_, Option<u8>>(0)).optional()?.flatten())
}

/// A new guest and the session token for their cookie.
pub fn create_guest(conn: &Connection) -> Result<(Player, String)> {
    let name = suggested_name();
    let now = now();
    conn.execute("INSERT INTO players (name, created_at, seen_at) VALUES (?1, ?2, ?2)", params![name, now])?;
    let id = conn.last_insert_rowid();
    let t = new_session(conn, id)?;
    Ok((Player { id, name, email: None }, t))
}

pub fn clean_name(name: &str) -> Result<String> {
    let name: String = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err(oops("Pick a name first."));
    }
    if name.chars().count() > 24 {
        return Err(oops("Keep your name to 24 characters."));
    }
    Ok(name)
}

pub fn rename(conn: &Connection, id: i64, name: &str) -> Result<String> {
    let name = clean_name(name)?;
    conn.execute("UPDATE players SET name = ?1 WHERE id = ?2", params![name, id])?;
    Ok(name)
}

fn clean_email(email: &str) -> Result<String> {
    let email = email.trim().to_lowercase();
    let ok = email.len() <= 200
        && email.split_once('@').is_some_and(|(a, b)| !a.is_empty() && b.contains('.') && !b.starts_with('.') && !b.ends_with('.'));
    if !ok {
        return Err(oops("That email doesn't look right."));
    }
    Ok(email)
}

/// Turns a guest into an account: their games and name stay as they are.
pub fn claim(conn: &Connection, id: i64, email: &str, password: &str) -> Result<Player> {
    let email = clean_email(email)?;
    if password.chars().count() < 8 {
        return Err(oops("Use at least 8 characters for your password."));
    }
    let p = get(conn, id)?.ok_or_else(|| oops("unauthorized"))?;
    if p.claimed() {
        return Err(oops("This account is already saved."));
    }
    let taken: bool = conn.query_row("SELECT count(*) FROM players WHERE email = ?1", [&email], |r| r.get::<_, i64>(0))? > 0;
    if taken {
        return Err(oops("That email already has an account. Sign in instead."));
    }
    let hash = bcrypt::hash(password, bcrypt_cost())?;
    conn.execute("UPDATE players SET email = ?1, password_hash = ?2 WHERE id = ?3", params![email, hash, id])?;
    Ok(Player { email: Some(email), ..p })
}

fn bcrypt_cost() -> u32 {
    if cfg!(test) { 4 } else { bcrypt::DEFAULT_COST }
}

/// Checks an email and password. On success the browser's session moves to
/// the account; if it was an unclaimed guest, its games move too.
/// Returns the account and a fresh session token.
pub fn sign_in(conn: &mut Connection, guest: Option<i64>, email: &str, password: &str) -> Result<(Player, String)> {
    let email = email.trim().to_lowercase();
    let found: Option<(i64, String)> = conn
        .query_row("SELECT id, password_hash FROM players WHERE email = ?1 AND password_hash IS NOT NULL", [&email], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })
        .optional()?;
    let Some((id, hash)) = found else {
        return Err(oops("That email and password don't match."));
    };
    if !bcrypt::verify(password, &hash).unwrap_or(false) {
        return Err(oops("That email and password don't match."));
    }
    let tx = conn.transaction()?;
    if let Some(g) = guest.filter(|&g| g != id) {
        let guest_claimed: bool = tx.query_row("SELECT email IS NOT NULL FROM players WHERE id = ?1", [g], |r| r.get(0)).unwrap_or(true);
        if !guest_claimed {
            merge(&tx, g, id)?;
        }
    }
    let t = new_session(&tx, id)?;
    tx.commit()?;
    Ok((get(conn, id)?.expect("account"), t))
}

/// Moves a guest's games to `into`, except games between the two (which
/// would become a game against yourself).
fn merge(conn: &Connection, guest: i64, into: i64) -> Result<()> {
    conn.execute(
        "UPDATE games SET white_id = ?2 WHERE white_id = ?1 AND (black_id IS NULL OR black_id != ?2)",
        params![guest, into],
    )?;
    conn.execute(
        "UPDATE games SET black_id = ?2 WHERE black_id = ?1 AND (white_id IS NULL OR white_id != ?2)",
        params![guest, into],
    )?;
    conn.execute("UPDATE games SET creator_id = ?2 WHERE creator_id = ?1", params![guest, into])?;
    crate::friends::merge(conn, guest, into)?;
    conn.execute("UPDATE players SET merged_into = ?2 WHERE id = ?1", params![guest, into])?;
    conn.execute("DELETE FROM sessions WHERE player_id = ?1", [guest])?;
    Ok(())
}

pub fn sign_out(conn: &Connection, token: &str) -> Result<()> {
    conn.execute("DELETE FROM sessions WHERE token_hash = ?1", [sha256(token)])?;
    Ok(())
}

pub fn touch(conn: &Connection, id: i64) -> Result<()> {
    conn.execute("UPDATE players SET seen_at = ?1 WHERE id = ?2", params![now(), id])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Db;

    #[test]
    fn guest_claim_and_sign_in_elsewhere() {
        let db = Db::temp();
        let mut conn = db.write();
        let (a, ta) = create_guest(&conn).unwrap();
        assert!(!a.name.is_empty());
        assert_eq!(by_token(&conn, &ta).unwrap().unwrap().id, a.id);
        assert!(by_token(&conn, "nope").unwrap().is_none());

        assert!(claim(&conn, a.id, "bad", "password1").is_err());
        assert!(claim(&conn, a.id, "a@example.com", "short").is_err());
        let a = claim(&conn, a.id, " A@Example.com ", "password1").unwrap();
        assert_eq!(a.email.as_deref(), Some("a@example.com"));
        assert!(claim(&conn, a.id, "a@example.com", "password1").is_err());

        // A second browser plays a game as a guest, then signs in.
        let (b, _) = create_guest(&conn).unwrap();
        let (c, _) = create_guest(&conn).unwrap();
        conn.execute(
            "INSERT INTO games (id, creator_id, white_id, black_id, status, created_at, updated_at) VALUES ('g1', ?1, ?1, ?2, 'over', 'x', 'x')",
            params![b.id, c.id],
        )
        .unwrap();
        assert!(sign_in(&mut conn, Some(b.id), "a@example.com", "wrong").is_err());
        let (acct, tok) = sign_in(&mut conn, Some(b.id), "a@example.com", "password1").unwrap();
        assert_eq!(acct.id, a.id);
        assert_eq!(by_token(&conn, &tok).unwrap().unwrap().id, a.id);
        let white: i64 = conn.query_row("SELECT white_id FROM games WHERE id = 'g1'", [], |r| r.get(0)).unwrap();
        assert_eq!(white, a.id);
        // Someone else's claimed account trying to claim this email fails.
        assert!(claim(&conn, c.id, "a@example.com", "password1").is_err());
    }

    #[test]
    fn names_are_tidied() {
        assert_eq!(clean_name("  Big   Cheese ").unwrap(), "Big Cheese");
        assert!(clean_name("   ").is_err());
        assert!(clean_name(&"x".repeat(25)).is_err());
    }
}

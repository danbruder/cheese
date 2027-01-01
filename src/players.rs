//! Players. Everyone is a player from their first visit: a long-lived
//! cookie names a session row, which names a player. Claiming a name puts a
//! password on that same player, so nothing moves; the name is then theirs
//! alone. There's no email and no recovery (accounts from before 2026-12-29
//! have an email, which still signs them in). Signing in on another
//! browser points that browser's session at the account and moves the
//! guest's games over.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::db::now;
use crate::util::{oops, random_u32, sha256, token};

#[derive(Clone, Debug, Serialize)]
pub struct Player {
    pub id: i64,
    pub name: String,
    /// Only accounts from before names were claimed have one.
    pub email: Option<String>,
    /// The claimed name folded for comparing (`key_of`), once it's claimed.
    pub key: Option<String>,
    /// None until they change something.
    pub prefs: Option<Prefs>,
}

/// How someone likes the app set up. The page keeps a copy in the browser;
/// this one follows them when they sign in somewhere else.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prefs {
    /// New games against the computer are coached.
    pub coach: bool,
    /// The coach shows the best move and ranks your options ("Show moves").
    pub coach_help: bool,
    /// The moves and chat panels are open.
    pub moves: bool,
    pub chat: bool,
}

impl Player {
    pub fn claimed(&self) -> bool {
        self.key.is_some()
    }
}

const CHEESES: &[&str] = &[
    "Brie", "Gouda", "Feta", "Cheddar", "Gruyère", "Manchego", "Halloumi", "Comté", "Edam", "Havarti", "Stilton",
    "Camembert", "Pecorino", "Asiago", "Fontina", "Emmental", "Burrata", "Raclette", "Roquefort", "Taleggio",
];
const PIECES: &[&str] = &["Knight", "Bishop", "Rook", "Pawn", "Queen", "King", "Gambit", "Fork", "Castle", "Endgame"];

pub fn suggested_name() -> String {
    let r = random_u32() as usize;
    format!("{}{}", CHEESES[r % CHEESES.len()], PIECES[(r / CHEESES.len()) % PIECES.len()])
}

fn row(r: &rusqlite::Row) -> rusqlite::Result<Player> {
    Ok(Player { id: r.get(0)?, name: r.get(1)?, email: r.get(2)?, key: r.get(3)?, prefs: r.get::<_, Option<String>>(4)?.and_then(|s| serde_json::from_str(&s).ok()) })
}

pub fn get(conn: &Connection, id: i64) -> Result<Option<Player>> {
    Ok(conn.query_row("SELECT id, name, email, name_key, prefs FROM players WHERE id = ?1", [id], row).optional()?)
}

pub fn by_token(conn: &Connection, token: &str) -> Result<Option<Player>> {
    Ok(conn
        .query_row(
            "SELECT p.id, p.name, p.email, p.name_key, p.prefs FROM sessions s JOIN players p ON p.id = s.player_id WHERE s.token_hash = ?1",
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
    let mut name = suggested_name();
    while claimed_by(conn, &name)?.is_some() {
        name = format!("{}{}", suggested_name(), 2 + random_u32() % 998);
    }
    let now = now();
    conn.execute("INSERT INTO players (name, created_at, seen_at) VALUES (?1, ?2, ?2)", params![name, now])?;
    let id = conn.last_insert_rowid();
    let t = new_session(conn, id)?;
    Ok((Player { id, name, email: None, key: None, prefs: None }, t))
}

/// Names are one word: letters (any language), digits and - _ ' . only.
pub fn clean_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(oops("Pick a name first."));
    }
    if name.contains(char::is_whitespace) {
        return Err(oops("Names can't have spaces. Try one word, like BigCheese."));
    }
    if name.chars().count() > 24 {
        return Err(oops("Keep your name to 24 characters."));
    }
    let ok = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '\'' | '.');
    if !name.chars().all(ok) || !name.contains(char::is_alphanumeric) {
        return Err(oops("Names can only have letters, numbers and - _ ' ."));
    }
    Ok(name.into())
}

/// A name folded for comparing: "Dan", "dan" and "D an" are one name.
pub fn key_of(name: &str) -> String {
    name.split_whitespace().collect::<String>().to_lowercase()
}

/// Who has claimed this name.
pub fn claimed_by(conn: &Connection, name: &str) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT id FROM players WHERE name_key = ?1", [key_of(name)], |r| r.get(0)).optional()?)
}

/// `clean_name`, if nobody else has claimed it.
fn free_name(conn: &Connection, id: i64, name: &str) -> Result<String> {
    let name = clean_name(name)?;
    match claimed_by(conn, &name)? {
        Some(other) if other != id => Err(oops(format!("“{name}” is already claimed. Sign in if it's yours, or pick another name."))),
        _ => Ok(name),
    }
}

/// Changes your name; if it's claimed, the new one is claimed instead.
pub fn rename(conn: &Connection, id: i64, name: &str) -> Result<String> {
    let name = free_name(conn, id, name)?;
    conn.execute(
        "UPDATE players SET name = ?1, name_key = CASE WHEN name_key IS NULL THEN NULL ELSE ?2 END WHERE id = ?3",
        params![name, key_of(&name), id],
    )?;
    Ok(name)
}

pub fn set_prefs(conn: &Connection, id: i64, prefs: &Prefs) -> Result<()> {
    conn.execute("UPDATE players SET prefs = ?1 WHERE id = ?2", params![serde_json::to_string(prefs)?, id])?;
    Ok(())
}

/// Accounts claimed with an email, before names were unique, get their name.
/// If two have the same one, the oldest keeps it and the next is "Dan2".
pub fn give_names(conn: &mut Connection) -> Result<()> {
    let tx = conn.transaction()?;
    let old: Vec<(i64, String)> = tx
        .prepare("SELECT id, name FROM players WHERE password_hash IS NOT NULL AND name_key IS NULL ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (id, name) in old {
        // "@" is what tells an email from a name when signing in.
        let base: String = name.chars().filter(|c| !c.is_whitespace() && *c != '@').collect();
        let base = if base.is_empty() { suggested_name() } else { base };
        let mut name = base.clone();
        let mut n = 2;
        while claimed_by(&tx, &name)?.is_some() {
            name = format!("{base}{n}");
            n += 1;
        }
        tx.execute("UPDATE players SET name = ?1, name_key = ?2 WHERE id = ?3", params![name, key_of(&name), id])?;
    }
    tx.commit()?;
    Ok(())
}

/// Hashing takes a good fraction of a second of one core, so only a couple
/// run at once, off the async threads and with no database connection held.
static HASHING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

pub async fn hash(password: String) -> Result<String> {
    let _permit = HASHING.acquire().await?;
    Ok(tokio::task::spawn_blocking(move || bcrypt::hash(password, bcrypt_cost())).await??)
}

pub async fn verify(password: String, stored: String) -> bool {
    let Ok(_permit) = HASHING.acquire().await else { return false };
    tokio::task::spawn_blocking(move || bcrypt::verify(password, &stored).unwrap_or(false)).await.unwrap_or(false)
}

fn bcrypt_cost() -> u32 {
    if cfg!(test) { 4 } else { bcrypt::DEFAULT_COST }
}

/// Whether this player can claim this name with this password, before the
/// slow hashing.
pub fn check_claim(conn: &Connection, id: i64, name: &str, password: &str) -> Result<()> {
    if get(conn, id)?.ok_or_else(|| oops("unauthorized"))?.claimed() {
        return Err(oops("You've already claimed a name."));
    }
    free_name(conn, id, name)?;
    match password.chars().count() {
        0..6 => Err(oops("Use at least 6 characters for your password.")),
        6..=128 => Ok(()),
        _ => Err(oops("That password is too long.")),
    }
}

/// Turns a guest into an account: their games and friends stay as they are.
/// `hash` is the password's, after `check_claim`.
pub fn claim(conn: &Connection, id: i64, name: &str, hash: &str) -> Result<Player> {
    let name = free_name(conn, id, name)?;
    conn.execute(
        "UPDATE players SET name = ?1, name_key = ?2, password_hash = ?3 WHERE id = ?4 AND name_key IS NULL",
        params![name, key_of(&name), hash, id],
    )?;
    get(conn, id)?.ok_or_else(|| oops("unauthorized"))
}

pub const WRONG: &str = "That name and password don't match.";

/// The account and password hash for a claimed name (or an older account's
/// email: names never have an "@").
pub fn account(conn: &Connection, who: &str) -> Result<Option<(i64, String)>> {
    Ok(conn
        .query_row(
            "SELECT id, password_hash FROM players WHERE password_hash IS NOT NULL AND (name_key = ?1 OR (instr(?1, '@') AND email = ?1))",
            [key_of(who)],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Signs in to an account whose password has been checked. An unclaimed
/// guest's games and friends move into it. Returns a fresh session token.
pub fn sign_in(conn: &mut Connection, guest: Option<i64>, id: i64) -> Result<(Player, String)> {
    let tx = conn.transaction()?;
    if let Some(g) = guest.filter(|&g| g != id) {
        if get(&tx, g)?.is_some_and(|p| !p.claimed()) {
            merge(&tx, g, id)?;
        }
    }
    let t = new_session(&tx, id)?;
    tx.commit()?;
    Ok((get(conn, id)?.expect("account"), t))
}

/// Claimed names matching what someone's typed: names starting with it
/// first, then names containing it. Never you.
pub fn search(conn: &Connection, me: i64, typed: &str, limit: i64) -> Result<Vec<(i64, String)>> {
    let q = key_of(typed);
    if q.is_empty() {
        return Ok(vec![]);
    }
    let mut st = conn.prepare(
        "SELECT id, name FROM players WHERE id != ?1 AND instr(name_key, ?2) > 0
         ORDER BY instr(name_key, ?2) = 1 DESC, length(name_key), name_key LIMIT ?3",
    )?;
    let rows = st.query_map(params![me, q, limit], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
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
    crate::boards::merge(conn, guest, into)?;
    // The old points ladder's (see migration 0012).
    conn.execute("UPDATE OR IGNORE scores SET player_id = ?2 WHERE player_id = ?1", [guest, into])?;
    // The account's own preferences win over the guest's.
    conn.execute(
        "UPDATE players SET prefs = COALESCE(prefs, (SELECT prefs FROM players WHERE id = ?1)) WHERE id = ?2",
        params![guest, into],
    )?;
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

        assert!(check_claim(&conn, a.id, "Big Cheese", "password").is_err());
        assert!(check_claim(&conn, a.id, "Ann", "short").is_err());
        check_claim(&conn, a.id, "Ann", "secret").unwrap();
        let a = claim(&conn, a.id, " Ann ", "hash").unwrap();
        assert!(a.claimed() && a.name == "Ann");
        assert!(check_claim(&conn, a.id, "Other", "secret").is_err(), "one name each");

        // A second browser plays a game as a guest, then signs in.
        let (b, _) = create_guest(&conn).unwrap();
        let (c, _) = create_guest(&conn).unwrap();
        conn.execute(
            "INSERT INTO games (id, creator_id, white_id, black_id, status, created_at, updated_at) VALUES ('g1', ?1, ?1, ?2, 'over', 'x', 'x')",
            params![b.id, c.id],
        )
        .unwrap();
        assert_eq!(account(&conn, "ann").unwrap(), Some((a.id, "hash".into())));
        assert!(account(&conn, "nobody").unwrap().is_none());
        let (acct, tok) = sign_in(&mut conn, Some(b.id), a.id).unwrap();
        assert_eq!(acct.id, a.id);
        assert_eq!(by_token(&conn, &tok).unwrap().unwrap().id, a.id);
        let white: i64 = conn.query_row("SELECT white_id FROM games WHERE id = 'g1'", [], |r| r.get(0)).unwrap();
        assert_eq!(white, a.id);
        // Nobody else can claim the name or go by it.
        assert!(check_claim(&conn, c.id, "ANN", "secret").is_err());
        assert!(claim(&conn, c.id, "ann", "hash").is_err());
        assert!(rename(&conn, c.id, "ann").is_err());
        // A new name frees the old one.
        rename(&conn, a.id, "ANN").unwrap();
        rename(&conn, a.id, "Annie").unwrap();
        assert!(account(&conn, "ann").unwrap().is_none());
        rename(&conn, c.id, "ann").unwrap();
        assert!(!get(&conn, c.id).unwrap().unwrap().claimed());
        let found: Vec<_> = search(&conn, c.id, "NNI", 5).unwrap();
        assert_eq!(found, [(a.id, "Annie".to_string())]);
        assert!(search(&conn, a.id, "ann", 5).unwrap().is_empty(), "not you, and not guests");
        assert!(search(&conn, c.id, "%", 5).unwrap().is_empty());
    }

    #[test]
    fn names_are_tidied() {
        assert_eq!(clean_name(" BigCheese ").unwrap(), "BigCheese");
        assert!(clean_name("   ").is_err());
        assert!(clean_name("Big Cheese").is_err());
        assert!(clean_name("a@b.c").is_err());
        assert!(clean_name("Gruyère_7").is_ok());
        assert!(clean_name(&"x".repeat(25)).is_err());
    }
}

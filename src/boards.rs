//! The free-form board: no rules and no turns. Its owner puts any piece
//! anywhere, and anyone with the link watches live and can join the owner's
//! video call. Positions can be saved by name (`setups`). Everything is in
//! the database; a `Room` is only who's here right now.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

use crate::db::{now, Db};
use crate::friends;
use crate::players;
use crate::presence::Presence;
use crate::util::{oops, token};

/// What people see it called in link previews (`boardName` in `Main.elm` is
/// the page's).
pub const NAME: &str = "Cheese Board";
/// Socket and call ids start with this, so they can't be a game's.
pub const PREFIX: &str = "b-";

const START: &str = "RNBQKBNRPPPPPPPP................................pppppppprnbqkbnr";
/// How many steps undo goes back.
const STEPS: usize = 200;
const SHOWN_WATCHERS: usize = 12;
const MAX_SETUPS: i64 = 200;
const MAX_NAME: usize = 60;

/// A position, and the squares of the move that made it (for the highlight).
#[derive(Clone, Serialize, Deserialize, PartialEq, Debug)]
struct Step {
    board: String,
    last: Option<(u8, u8)>,
}

struct Board {
    owner: i64,
    steps: Vec<Step>,
    at: usize,
}

#[derive(Deserialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Action {
    /// The whole board after an edit, 64 characters as in `chess::encode`.
    Set {
        board: String,
        #[serde(default)]
        last: Option<(u8, u8)>,
    },
    Undo,
    Redo,
    /// You're in the video call now, or out of it.
    Call { on: bool },
}

#[derive(Default)]
struct Here {
    /// Counts changes, so a page knows which of its edits a snapshot has.
    rev: u64,
    online: HashMap<i64, usize>,
    calling: HashSet<i64>,
    sockets: usize,
    /// Whose board it is, as of the last arrival.
    owner: i64,
    /// Friends the owner asked over, and whether they said not now. It lasts
    /// until they come or the owner leaves.
    asked: HashMap<i64, bool>,
}

pub struct Room {
    id: String,
    pub tx: broadcast::Sender<()>,
    here: Mutex<Here>,
}

#[derive(Clone)]
pub struct Boards {
    db: Db,
    presence: Presence,
    rooms: Arc<Mutex<HashMap<String, Arc<Room>>>>,
}

fn check(board: &str) -> Result<()> {
    if board.len() == 64 && board.bytes().all(|b| b".PNBRQKpnbrqk".contains(&b)) {
        return Ok(());
    }
    Err(oops("That isn't a chess board."))
}

fn load(conn: &Connection, id: &str) -> Result<Option<Board>> {
    let row = conn
        .query_row("SELECT owner_id, steps, at FROM boards WHERE id = ?1", [id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, usize>(2)?))
        })
        .optional()?;
    let Some((owner, steps, at)) = row else { return Ok(None) };
    Ok(Some(Board { owner, steps: serde_json::from_str(&steps)?, at }))
}

/// Whose board this is.
pub fn owner(conn: &Connection, id: &str) -> Result<Option<i64>> {
    Ok(conn.query_row("SELECT owner_id FROM boards WHERE id = ?1", [id], |r| r.get(0)).optional()?)
}

/// A player's own board, made the first time they open it. (Signing in can
/// bring a guest's along: then it's the one used last.)
pub fn mine(conn: &Connection, player: i64) -> Result<String> {
    let found = conn
        .query_row("SELECT id FROM boards WHERE owner_id = ?1 ORDER BY updated_at DESC, rowid DESC LIMIT 1", [player], |r| r.get(0))
        .optional()?;
    if let Some(id) = found {
        return Ok(id);
    }
    let id = token(8);
    let steps = serde_json::to_string(&[Step { board: START.into(), last: None }])?;
    conn.execute(
        "INSERT INTO boards (id, owner_id, steps, at, created_at, updated_at) VALUES (?1, ?2, ?3, 0, ?4, ?4)",
        params![id, player, steps, now()],
    )?;
    Ok(id)
}

/// A guest signed in: their boards and setups are the account's now.
pub fn merge(conn: &Connection, guest: i64, into: i64) -> Result<()> {
    conn.execute("UPDATE boards SET owner_id = ?2 WHERE owner_id = ?1", params![guest, into])?;
    conn.execute("UPDATE setups SET player_id = ?2 WHERE player_id = ?1", params![guest, into])?;
    Ok(())
}

// ------------------------------------------------------------ setups

/// A player's saved positions, newest first.
pub fn setups(conn: &Connection, player: i64) -> Result<Vec<Value>> {
    let mut st = conn.prepare("SELECT id, name, board FROM setups WHERE player_id = ?1 ORDER BY updated_at DESC, id DESC")?;
    let rows = st.query_map([player], |r| {
        Ok(json!({"id": r.get::<_, i64>(0)?, "name": r.get::<_, String>(1)?, "board": r.get::<_, String>(2)?}))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Saves a position. A name you've used already is replaced (the page says so).
pub fn save_setup(conn: &Connection, player: i64, name: &str, board: &str) -> Result<()> {
    check(board)?;
    let name = name.trim();
    if name.is_empty() {
        return Err(oops("Give it a name first."));
    }
    if name.chars().count() > MAX_NAME {
        return Err(oops(format!("Keep the name under {MAX_NAME} characters.")));
    }
    let mut st = conn.prepare("SELECT id, name FROM setups WHERE player_id = ?1")?;
    let all: Vec<(i64, String)> = st.query_map([player], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
    if let Some((id, _)) = all.iter().find(|(_, n)| n.to_lowercase() == name.to_lowercase()) {
        conn.execute("UPDATE setups SET name = ?2, board = ?3, updated_at = ?4 WHERE id = ?1", params![id, name, board, now()])?;
        return Ok(());
    }
    if all.len() as i64 >= MAX_SETUPS {
        return Err(oops(format!("You can keep {MAX_SETUPS} setups. Delete one to save another.")));
    }
    conn.execute(
        "INSERT INTO setups (player_id, name, board, updated_at) VALUES (?1, ?2, ?3, ?4)",
        params![player, name, board, now()],
    )?;
    Ok(())
}

pub fn delete_setup(conn: &Connection, player: i64, id: i64) -> Result<()> {
    conn.execute("DELETE FROM setups WHERE id = ?1 AND player_id = ?2", params![id, player])?;
    Ok(())
}

// ------------------------------------------------------------ live

impl Boards {
    pub fn new(db: Db, presence: Presence) -> Boards {
        Boards { db, presence, rooms: Arc::default() }
    }

    /// A page opened the board. Pair with `leave`.
    pub fn arrive(&self, id: &str, player: Option<i64>) -> Result<Option<Arc<Room>>> {
        let Some(owner) = owner(&self.db.read(), id)? else { return Ok(None) };
        let mut rooms = self.rooms.lock().unwrap();
        let room = rooms
            .entry(id.to_string())
            .or_insert_with(|| Arc::new(Room { id: id.into(), tx: broadcast::channel(16).0, here: Mutex::default() }))
            .clone();
        let mut here = room.here.lock().unwrap();
        here.sockets += 1;
        here.owner = owner;
        if let Some(p) = player {
            here.asked.remove(&p);
            *here.online.entry(p).or_default() += 1;
        }
        drop(here);
        drop(rooms);
        let _ = room.tx.send(());
        self.presence.bump();
        Ok(Some(room))
    }

    pub fn leave(&self, room: &Room, player: Option<i64>) {
        let mut rooms = self.rooms.lock().unwrap();
        let mut here = room.here.lock().unwrap();
        here.sockets -= 1;
        if let Some(p) = player {
            let left = here.online.get(&p).copied().unwrap_or(1) - 1;
            if left == 0 {
                here.online.remove(&p);
                here.calling.remove(&p);
                if p == here.owner {
                    here.asked.clear();
                }
            } else {
                here.online.insert(p, left);
            }
        }
        if here.sockets == 0 {
            rooms.remove(&room.id);
        }
        drop(here);
        drop(rooms);
        let _ = room.tx.send(());
        self.presence.bump();
    }

    /// The boards whose owners are at them right now, by owner.
    pub fn open(&self) -> HashMap<i64, String> {
        let rooms = self.rooms.lock().unwrap();
        rooms
            .values()
            .filter_map(|r| {
                let here = r.here.lock().unwrap();
                here.online.contains_key(&here.owner).then(|| (here.owner, r.id.clone()))
            })
            .collect()
    }

    /// Who's asking this player over to their board: `(board, owner)`.
    pub fn invites(&self, player: i64) -> Vec<(String, i64)> {
        let rooms = self.rooms.lock().unwrap();
        let mut out: Vec<_> = rooms
            .values()
            .filter_map(|r| {
                let here = r.here.lock().unwrap();
                (here.asked.get(&player) == Some(&false)).then(|| (r.id.clone(), here.owner))
            })
            .collect();
        out.sort();
        out
    }

    /// The owner, at their board, asks a friend who's online to come and
    /// watch: it pops up on the friend's page.
    pub fn invite(&self, me: i64, friend: i64) -> Result<()> {
        if friends::between(&self.db.read(), me, friend)? != "friend" {
            return Err(oops("You can only invite friends."));
        }
        if !self.presence.online(friend) {
            return Err(oops("They're not online right now."));
        }
        let room = self.open().get(&me).and_then(|id| self.rooms.lock().unwrap().get(id).cloned());
        let room = room.ok_or_else(|| oops("Open your board first."))?;
        let mut here = room.here.lock().unwrap();
        if !here.online.contains_key(&friend) {
            here.asked.insert(friend, false);
        }
        drop(here);
        let _ = room.tx.send(());
        self.presence.bump();
        Ok(())
    }

    /// Not now, to an invite.
    pub fn decline(&self, me: i64, id: &str) {
        let room = self.rooms.lock().unwrap().get(id).cloned();
        let Some(room) = room else { return };
        if let Some(declined) = room.here.lock().unwrap().asked.get_mut(&me) {
            *declined = true;
        }
        let _ = room.tx.send(());
        self.presence.bump();
    }

    /// Whether the owner is in the board's call, so people watching can join.
    pub fn call_is_on(&self, id: &str, owner: i64) -> bool {
        let room = self.rooms.lock().unwrap().get(id).cloned();
        room.is_some_and(|r| r.here.lock().unwrap().calling.contains(&owner))
    }

    pub fn player_changed(&self, player: i64) {
        for room in self.rooms.lock().unwrap().values() {
            if room.here.lock().unwrap().online.contains_key(&player) {
                let _ = room.tx.send(());
            }
        }
    }

    pub fn view(&self, room: &Room, viewer: Option<i64>) -> Result<Value> {
        // Held while reading, so `rev` belongs to this very board (`act`
        // holds it while writing).
        let here = room.here.lock().unwrap();
        let conn = self.db.read();
        let b = load(&conn, &room.id)?.ok_or_else(|| oops("That board is gone."))?;
        let step = &b.steps[b.at];
        let name = |id: i64| players::get(&conn, id).ok().flatten().map(|p| p.name);
        let named = |ids: &[i64]| ids.iter().take(SHOWN_WATCHERS).filter_map(|id| name(*id)).collect::<Vec<_>>();
        let mut watching: Vec<i64> = here.online.keys().copied().filter(|id| *id != b.owner && Some(*id) != viewer).collect();
        watching.sort_unstable();
        let call = viewer.map(|me| {
            let mut others: Vec<i64> = here.calling.iter().copied().filter(|p| *p != me).collect();
            others.sort_unstable_by_key(|p| (*p != b.owner, *p));
            json!({
                "id": format!("{PREFIX}{}", room.id),
                "you": here.calling.contains(&me),
                "them": others.contains(&b.owner),
                "others": named(&others),
            })
        });
        // Only the owner sees who they asked, and who's come.
        let mine = viewer == Some(b.owner);
        let ids = |declined: bool| here.asked.iter().filter(|(_, d)| **d == declined).map(|(p, _)| *p).collect::<Vec<_>>();
        Ok(json!({
            "asked": if mine { ids(false) } else { vec![] },
            "declined": if mine { ids(true) } else { vec![] },
            "here": if mine { watching.clone() } else { vec![] },
            "id": room.id,
            "owner": name(b.owner),
            "ownerHere": here.online.contains_key(&b.owner),
            "mine": mine,
            "board": step.board,
            "last": step.last,
            "rev": here.rev,
            "undo": b.at > 0,
            "redo": b.at + 1 < b.steps.len(),
            "watchers": { "count": watching.len(), "names": named(&watching) },
            "call": call,
        }))
    }

    pub fn act(&self, room: &Room, player: i64, action: Action) -> Result<()> {
        let mut here = room.here.lock().unwrap();
        if let Action::Call { on } = action {
            let changed = if on { here.calling.insert(player) } else { here.calling.remove(&player) };
            if changed {
                let _ = room.tx.send(());
            }
            return Ok(());
        }
        let conn = self.db.write();
        let mut b = load(&conn, &room.id)?.ok_or_else(|| oops("That board is gone."))?;
        if b.owner != player {
            return Err(oops("Only the board's owner can move the pieces."));
        }
        match action {
            Action::Set { board, last } => {
                check(&board)?;
                if last.is_some_and(|(from, to)| from > 63 || to > 63) {
                    return Err(oops("That isn't on the board."));
                }
                if b.steps[b.at].board != board {
                    b.steps.truncate(b.at + 1);
                    b.steps.push(Step { board, last });
                    let extra = b.steps.len().saturating_sub(STEPS + 1);
                    b.steps.drain(..extra);
                    b.at = b.steps.len() - 1;
                }
            }
            Action::Undo => b.at = b.at.saturating_sub(1),
            Action::Redo => b.at = (b.at + 1).min(b.steps.len() - 1),
            Action::Call { .. } => {}
        }
        conn.execute(
            "UPDATE boards SET steps = ?2, at = ?3, updated_at = ?4 WHERE id = ?1",
            params![room.id, serde_json::to_string(&b.steps)?, b.at, now()],
        )?;
        here.rev += 1;
        let _ = room.tx.send(());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_position_with_undo() {
        let db = Db::temp();
        let (me, other) = {
            let c = db.write();
            (players::create_guest(&c).unwrap().0.id, players::create_guest(&c).unwrap().0.id)
        };
        let id = mine(&db.write(), me).unwrap();
        assert_eq!(mine(&db.write(), me).unwrap(), id);
        let boards = Boards::new(db.clone(), Presence::default());
        assert!(boards.arrive("nope", None).unwrap().is_none());
        let room = boards.arrive(&id, Some(me)).unwrap().unwrap();
        let set = |board: &str| Action::Set { board: board.into(), last: None };
        // Ten queens and no king.
        let queens = format!("{}{}", "Q".repeat(10), ".".repeat(54));
        assert!(boards.act(&room, other, set(&queens)).is_err(), "not theirs");
        assert!(boards.act(&room, me, set("Q")).is_err());
        assert!(boards.act(&room, me, set(&"x".repeat(64))).is_err());
        boards.act(&room, me, set(&queens)).unwrap();
        let v = boards.view(&room, Some(me)).unwrap();
        assert_eq!((&v["board"], &v["undo"], &v["redo"], &v["rev"]), (&json!(queens), &json!(true), &json!(false), &json!(1)));
        boards.act(&room, me, Action::Undo).unwrap();
        boards.act(&room, me, Action::Undo).unwrap();
        let v = boards.view(&room, None).unwrap();
        assert_eq!((&v["board"], &v["undo"], &v["redo"], &v["mine"]), (&json!(START), &json!(false), &json!(true), &json!(false)));
        boards.act(&room, me, Action::Redo).unwrap();
        // It's all still there after everyone's left.
        boards.leave(&room, Some(me));
        assert!(boards.rooms.lock().unwrap().is_empty());
        let room = boards.arrive(&id, None).unwrap().unwrap();
        assert_eq!(boards.view(&room, None).unwrap()["board"], json!(queens));
        for i in 0..STEPS + 20 {
            let mut b = ".".repeat(64);
            b.replace_range(i % 64..i % 64 + 1, "n");
            boards.act(&room, me, set(&b)).unwrap();
        }
        assert_eq!(load(&db.read(), &id).unwrap().unwrap().steps.len(), STEPS + 1);
    }

    #[test]
    fn setups_by_name() {
        let db = Db::temp();
        let c = db.write();
        let (me, _) = players::create_guest(&c).unwrap();
        let (other, _) = players::create_guest(&c).unwrap();
        assert!(save_setup(&c, me.id, "  ", START).is_err());
        assert!(save_setup(&c, me.id, "x", "bad").is_err());
        save_setup(&c, me.id, "Back rank", START).unwrap();
        save_setup(&c, me.id, "Pin", START).unwrap();
        let empty = ".".repeat(64);
        save_setup(&c, me.id, "back RANK ", &empty).unwrap();
        let all = setups(&c, me.id).unwrap();
        assert_eq!(all.len(), 2);
        let back = all.iter().find(|s| s["name"] == "back RANK").unwrap();
        assert_eq!(back["board"], json!(empty));
        delete_setup(&c, other.id, back["id"].as_i64().unwrap()).unwrap();
        assert_eq!(setups(&c, me.id).unwrap().len(), 2, "only your own");
        merge(&c, me.id, other.id).unwrap();
        assert_eq!(setups(&c, other.id).unwrap().len(), 2);
        delete_setup(&c, other.id, back["id"].as_i64().unwrap()).unwrap();
        assert_eq!(setups(&c, other.id).unwrap().len(), 1);
    }
}

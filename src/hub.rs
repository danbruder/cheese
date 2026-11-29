//! Live games. Each game someone has open is a `Room` in memory: the game,
//! who is connected, and a channel that tells every open socket to send its
//! viewer a fresh snapshot. The database is written on every change, so a
//! room can be dropped and loaded again at any time.

use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

use crate::chat;
use crate::db::{now_ms, Db};
use crate::util::oops;
use crate::game::{Game, Names};
use crate::players;

pub struct Room {
    pub game: Mutex<Game>,
    pub tx: broadcast::Sender<()>,
    /// Who just typed in the chat (not saved, not part of the snapshot).
    pub typing: broadcast::Sender<i64>,
    online: Mutex<HashMap<i64, usize>>,
    sockets: AtomicU64,
    timer: AtomicU64,
}

#[derive(Clone)]
pub struct Hub {
    db: Db,
    rooms: Arc<Mutex<HashMap<String, Arc<Room>>>>,
}

/// What a player can ask for over the game's socket.
#[derive(serde::Deserialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Action {
    Join,
    Move { uci: String },
    Resign,
    Abort,
    OfferDraw,
    DeclineDraw,
    Rematch,
    Chat { text: String },
    Typing,
}

impl Hub {
    pub fn new(db: Db) -> Hub {
        Hub { db, rooms: Arc::default() }
    }

    fn wrap(game: Game) -> Arc<Room> {
        Arc::new(Room {
            game: Mutex::new(game),
            tx: broadcast::channel(16).0,
            typing: broadcast::channel(16).0,
            online: Mutex::default(),
            sockets: AtomicU64::new(0),
            timer: AtomicU64::new(0),
        })
    }

    pub fn room(&self, id: &str) -> Result<Option<Arc<Room>>> {
        if let Some(r) = self.rooms.lock().unwrap().get(id) {
            return Ok(Some(r.clone()));
        }
        let Some(game) = Game::load(&self.db.read(), id)? else {
            return Ok(None);
        };
        let mut rooms = self.rooms.lock().unwrap();
        let room = rooms.entry(id.to_string()).or_insert_with(|| Self::wrap(game)).clone();
        drop(rooms);
        self.arm(&room);
        Ok(Some(room))
    }

    /// Saves a new game and opens its room.
    pub fn create(&self, game: Game) -> Result<Arc<Room>> {
        game.save(&self.db.write())?;
        let id = game.id.clone();
        let room = Self::wrap(game);
        self.rooms.lock().unwrap().insert(id, room.clone());
        Ok(room)
    }

    pub fn view(&self, room: &Room, viewer: Option<i64>) -> Value {
        let game = room.game.lock().unwrap().clone();
        let conn = self.db.read();
        let name = |id: Option<i64>| {
            id.and_then(|id| players::get(&conn, id).ok().flatten()).map(|p| {
                let claimed = p.claimed();
                (p.name, claimed)
            })
        };
        let names = Names { white: name(game.white), black: name(game.black) };
        let chat = chat::recent(&conn, &game.id, viewer, game.white, game.black).unwrap_or_default();
        drop(conn);
        let online = room.online.lock().unwrap().clone();
        let mut v = game.view(viewer, &names, &|id| online.get(&id).copied().unwrap_or(0) > 0, now_ms());
        v["chat"] = Value::Array(chat);
        v
    }

    pub fn connect(&self, room: &Arc<Room>, player: Option<i64>) {
        room.sockets.fetch_add(1, Ordering::SeqCst);
        if let Some(p) = player {
            *room.online.lock().unwrap().entry(p).or_default() += 1;
            let _ = room.tx.send(());
        }
    }

    pub fn disconnect(&self, room: &Arc<Room>, player: Option<i64>) {
        if let Some(p) = player {
            let mut online = room.online.lock().unwrap();
            if let Some(n) = online.get_mut(&p) {
                *n = n.saturating_sub(1);
            }
            drop(online);
            let _ = room.tx.send(());
        }
        if room.sockets.fetch_sub(1, Ordering::SeqCst) == 1 {
            // Nobody's watching: forget the room (it's all in the database),
            // unless a clock is running, whose timer keeps its own handle.
            let id = room.game.lock().unwrap().id.clone();
            let mut rooms = self.rooms.lock().unwrap();
            if room.sockets.load(Ordering::SeqCst) == 0 {
                rooms.remove(&id);
            }
        }
    }

    /// Applies a player's action, saves it and tells everyone watching.
    pub fn act(&self, room: &Arc<Room>, player: i64, action: Action) -> Result<()> {
        if let Action::Typing = action {
            if room.game.lock().unwrap().side_of(player).is_some() {
                let _ = room.typing.send(player);
            }
            return Ok(());
        }
        if let Action::Chat { text } = &action {
            let id = {
                let g = room.game.lock().unwrap();
                if g.side_of(player).is_none() {
                    return Err(oops("Only the players can chat."));
                }
                g.id.clone()
            };
            chat::post(&self.db.write(), &id, player, text)?;
            let _ = room.tx.send(());
            return Ok(());
        }
        let now = now_ms();
        let mut new_game = None;
        {
            let mut g = room.game.lock().unwrap();
            let before = g.clone();
            let res = match action {
                Action::Join => g.join(player).map(|_| ()),
                Action::Move { uci } => g.play(player, &uci, now),
                Action::Resign => g.resign(player, now),
                Action::Abort => g.abort(player),
                Action::OfferDraw => g.offer_draw(player, now),
                Action::DeclineDraw => g.decline_draw(player),
                Action::Rematch => g.rematch(player).map(|n| new_game = n),
                Action::Chat { .. } | Action::Typing => Ok(()),
            };
            if let Err(e) = res {
                // A failed action may still have ended the game on time.
                if g.status != before.status {
                    g.save(&self.db.write())?;
                    drop(g);
                    self.changed(room);
                }
                return Err(e);
            }
            if let Some(n) = &new_game {
                n.save(&self.db.write())?;
            }
            g.save(&self.db.write())?;
        }
        if let Some(n) = new_game {
            let id = n.id.clone();
            self.rooms.lock().unwrap().insert(id, Self::wrap(n));
        }
        self.changed(room);
        Ok(())
    }

    pub fn player_changed(&self, player: i64) {
        for room in self.rooms.lock().unwrap().values() {
            let g = room.game.lock().unwrap();
            if g.white == Some(player) || g.black == Some(player) {
                let _ = room.tx.send(());
            }
        }
    }

    fn changed(&self, room: &Arc<Room>) {
        let _ = room.tx.send(());
        self.arm(room);
    }

    /// Wakes up when the running clock would run out, and ends the game on
    /// time if nobody moved by then.
    fn arm(&self, room: &Arc<Room>) {
        let gen = room.timer.fetch_add(1, Ordering::SeqCst) + 1;
        let Some(at) = room.game.lock().unwrap().flag_at() else { return };
        let (hub, room) = (self.clone(), room.clone());
        tokio::spawn(async move {
            let wait = (at - now_ms()).max(0) as u64 + 25;
            tokio::time::sleep(std::time::Duration::from_millis(wait)).await;
            if room.timer.load(Ordering::SeqCst) != gen {
                return;
            }
            let flagged = {
                let mut g = room.game.lock().unwrap();
                let flagged = g.check_flag(now_ms());
                if flagged {
                    if let Err(e) = g.save(&hub.db.write()) {
                        tracing::error!(error = %e, "saving a flagged game");
                    }
                }
                flagged
            };
            if flagged {
                let _ = room.tx.send(());
            } else {
                hub.arm(&room);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chess::Side;
    use crate::game::{Status, TimeControl};

    #[tokio::test]
    async fn flag_falls_on_its_own() {
        let db = Db::temp();
        let hub = Hub::new(db.clone());
        let (a, b) = {
            let c = db.write();
            (players::create_guest(&c).unwrap().0.id, players::create_guest(&c).unwrap().0.id)
        };
        let mut g = Game::new(a, Side::White, Some(TimeControl { base_ms: 150, inc_ms: 0 }));
        g.join(b).unwrap();
        let room = hub.create(g).unwrap();
        let mut rx = room.tx.subscribe();
        hub.act(&room, a, Action::Move { uci: "e2e4".into() }).unwrap();
        hub.act(&room, b, Action::Move { uci: "e7e5".into() }).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                rx.recv().await.unwrap();
                if room.game.lock().unwrap().status == Status::Over {
                    break;
                }
            }
        })
        .await
        .expect("flag fell");
        let g = room.game.lock().unwrap().clone();
        assert_eq!(g.result.as_deref(), Some("0-1"));
        let saved = Game::load(&db.read(), &g.id).unwrap().unwrap();
        assert_eq!(saved.status, Status::Over);
        let v = hub.view(&room, Some(b));
        assert_eq!(v["you"], "black");
        assert_eq!(v["reason"], "timeout");
    }
}

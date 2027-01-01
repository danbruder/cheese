//! Live games. Each game someone has open is a `Room` in memory: the game,
//! who is connected, and a channel that tells every open socket to send its
//! viewer a fresh snapshot. The database is written on every change, so a
//! room can be dropped and loaded again at any time.

use anyhow::Result;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

use crate::chat;
use crate::chess::Side;
use crate::coach;
use crate::db::{now_ms, Db};
use crate::util::oops;
use crate::game::{Game, Names, Status};
use crate::friends;
use crate::ladder;
use crate::players;
use crate::presence::Presence;
use crate::store;

/// How many people watching a snapshot names (it counts them all).
const SHOWN_WATCHERS: usize = 12;

pub struct Room {
    pub game: Mutex<Game>,
    pub tx: broadcast::Sender<()>,
    /// Who just typed in the chat (not saved, not part of the snapshot).
    pub typing: broadcast::Sender<i64>,
    online: Mutex<HashMap<i64, usize>>,
    /// Whose pages say they're in the game's video call: players, and
    /// people watching.
    calling: Mutex<HashSet<i64>>,
    sockets: AtomicU64,
    timer: AtomicU64,
    /// The moves the coach is grading right now, so it starts once.
    ranking: Mutex<Option<Vec<String>>>,
}

/// Counting a game's best moves takes seconds of engine time: one at a time,
/// so games being played don't feel it.
static COUNTING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Clone)]
pub struct Hub {
    db: Db,
    presence: Presence,
    rooms: Arc<Mutex<HashMap<String, Arc<Room>>>>,
}

/// What a player can ask for over the game's socket.
#[derive(serde::Deserialize, Debug)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Action {
    Join,
    /// `ply` is how many moves the game had when the page made this one, so a
    /// move sent again after a dropped connection is played only once.
    Move {
        uci: String,
        #[serde(default)]
        ply: Option<usize>,
    },
    Resign,
    Abort,
    OfferDraw,
    DeclineDraw,
    Rematch,
    Chat {
        text: String,
        #[serde(default)]
        key: Option<String>,
    },
    Typing,
    /// You're in the video call now, or out of it.
    Call { on: bool },
    /// Coached games: a hint for your move, and taking your move back.
    Hint,
    TakeBack,
}

enum Kind {
    OfferDraw,
    Rematch,
    Other,
}

impl Hub {
    pub fn new(db: Db, presence: Presence) -> Hub {
        Hub { db, presence, rooms: Arc::default() }
    }

    fn wrap(game: Game) -> Arc<Room> {
        Arc::new(Room {
            game: Mutex::new(game),
            tx: broadcast::channel(16).0,
            typing: broadcast::channel(16).0,
            online: Mutex::default(),
            calling: Mutex::default(),
            sockets: AtomicU64::new(0),
            timer: AtomicU64::new(0),
            ranking: Mutex::default(),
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
        self.bot_turn(&room);
        Ok(Some(room))
    }

    /// Saves a new game and opens its room.
    pub fn create(&self, game: Game) -> Result<Arc<Room>> {
        game.save(&self.db.write())?;
        let id = game.id.clone();
        let room = Self::wrap(game);
        self.rooms.lock().unwrap().insert(id, room.clone());
        self.bot_turn(&room);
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
        let coached = game.coached().is_some() && viewer.is_some() && viewer.and_then(|v| game.side_of(v)) == game.coached();
        let notes = if coached { store::notes(&conn, &game.id).unwrap_or_default() } else { vec![] };
        // How you stand with the person you're playing, and who a waiting
        // game was made for.
        let them = viewer.and_then(|v| game.side_of(v)).and_then(|s| game.player(s.other()));
        let friend = match (viewer, them) {
            (Some(me), Some(them)) if game.bot.is_none() => friends::between(&conn, me, them).ok(),
            _ => None,
        };
        // Everyone here to watch, by name. Whoever opens a waiting game is
        // deciding whether to play, not watching.
        let online = room.online.lock().unwrap().clone();
        let mut here: Vec<i64> = online.keys().copied().filter(|id| game.status != Status::Waiting && game.side_of(*id).is_none()).collect();
        here.sort_unstable();
        let others: Vec<i64> = here.iter().copied().filter(|id| Some(*id) != viewer).collect();
        let named = |ids: &[i64]| ids.iter().take(SHOWN_WATCHERS).filter_map(|id| name(Some(*id))).map(|(n, _)| n).collect::<Vec<_>>();
        let watchers = json!({ "count": others.len(), "names": named(&others) });
        // The video call: who else is in it, players first.
        let call = game.call().zip(viewer).map(|(id, me)| {
            let calling = room.calling.lock().unwrap().clone();
            let mut others: Vec<i64> = calling.iter().copied().filter(|p| *p != me).collect();
            others.sort_unstable_by_key(|p| (game.side_of(*p).is_none(), *p));
            let them = others.iter().any(|p| game.side_of(*p).is_some());
            json!({ "id": id, "you": calling.contains(&me), "them": them, "others": named(&others) })
        });
        let invited = if viewer == Some(game.creator) && them.is_none() { friends::invited(&conn, &game.id).ok().flatten() } else { None };
        // Ranks, for people playing people.
        let rank = |id: Option<i64>| id.filter(|_| game.bot.is_none()).and_then(|id| ladder::rank_of(&conn, id).ok());
        let ranks = [("white", rank(game.white)), ("black", rank(game.black))];
        let mine = viewer.filter(|v| game.status == Status::Over && game.side_of(*v).is_some());
        let score = mine.and_then(|v| ladder::game_score(&conn, &game, v).ok().flatten());
        drop(conn);
        let mut v = game.view(viewer, &names, &|id| online.get(&id).copied().unwrap_or(0) > 0, now_ms());
        for (side, rank) in ranks {
            if let Some(rank) = rank.filter(|_| v[side].is_object()) {
                v[side]["rank"] = rank;
            }
        }
        v["score"] = json!(score);
        v["watchers"] = watchers;
        v["call"] = json!(call);
        v["friend"] = json!(friend);
        v["invited"] = json!(invited.map(|(name, declined)| json!({ "name": name, "declined": declined })));
        v["chat"] = Value::Array(chat);
        v["notes"] = Value::Array(notes);
        v
    }

    /// Whether a player has this game open.
    pub fn is_here(&self, id: &str, player: i64) -> bool {
        let room = self.rooms.lock().unwrap().get(id).cloned();
        room.is_some_and(|r| r.online.lock().unwrap().get(&player).copied().unwrap_or(0) > 0)
    }

    /// Whether one of a game's players is in this call right now (its id
    /// carries on through rematches), so people watching can join them.
    pub fn call_is_on(&self, call: &str) -> bool {
        let rooms: Vec<_> = self.rooms.lock().unwrap().values().cloned().collect();
        rooms.iter().any(|room| {
            let game = room.game.lock().unwrap().clone();
            game.call() == Some(call) && room.calling.lock().unwrap().iter().any(|p| game.side_of(*p).is_some())
        })
    }

    /// The game against another person each of these players is in right now
    /// (it's going, and they have it open).
    pub fn playing(&self) -> HashMap<i64, String> {
        let rooms: Vec<_> = self.rooms.lock().unwrap().values().cloned().collect();
        let mut out = HashMap::new();
        for room in rooms {
            let (id, players) = {
                let g = room.game.lock().unwrap();
                if g.status != Status::Active || g.bot.is_some() {
                    continue;
                }
                (g.id.clone(), [g.white, g.black])
            };
            let online = room.online.lock().unwrap();
            for p in players.into_iter().flatten().filter(|p| online.get(p).copied().unwrap_or(0) > 0) {
                out.insert(p, id.clone());
            }
        }
        out
    }

    pub fn connect(&self, room: &Arc<Room>, player: Option<i64>) {
        room.sockets.fetch_add(1, Ordering::SeqCst);
        if let Some(p) = player {
            *room.online.lock().unwrap().entry(p).or_default() += 1;
            let _ = room.tx.send(());
            self.presence.bump();
        }
    }

    pub fn disconnect(&self, room: &Arc<Room>, player: Option<i64>) {
        if let Some(p) = player {
            let mut online = room.online.lock().unwrap();
            if let Some(n) = online.get_mut(&p) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    online.remove(&p);
                    room.calling.lock().unwrap().remove(&p);
                }
            }
            drop(online);
            let _ = room.tx.send(());
            self.presence.bump();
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
        if let Action::Call { on } = action {
            if room.game.lock().unwrap().call().is_some() {
                let mut calling = room.calling.lock().unwrap();
                let changed = if on { calling.insert(player) } else { calling.remove(&player) };
                drop(calling);
                if changed {
                    let _ = room.tx.send(());
                }
            }
            return Ok(());
        }
        if let Action::Chat { text, key } = &action {
            let id = {
                let g = room.game.lock().unwrap();
                if g.status == Status::Waiting && g.side_of(player).is_none() {
                    return Err(oops("You can chat once the game starts."));
                }
                g.id.clone()
            };
            chat::post(&self.db.write(), &id, player, text, key.as_deref())?;
            let _ = room.tx.send(());
            return Ok(());
        }
        if let Action::Hint = action {
            return self.hint(room, player);
        }
        let review = match &action {
            Action::Move { uci, .. } => Some(uci.clone()),
            _ => None,
        };
        let now = now_ms();
        let mut new_game = None;
        let mut reviewing = None;
        let started_or_ended;
        {
            let mut g = room.game.lock().unwrap();
            if let Action::Move { uci, ply: Some(ply) } = &action {
                if *ply != g.pos.moves.len() {
                    let side = if ply % 2 == 0 { Side::White } else { Side::Black };
                    if g.side_of(player) == Some(side) && g.pos.moves.get(*ply) == Some(uci) {
                        return Ok(()); // it got here the first time
                    }
                    return Err(oops("The game moved on before that move got through."));
                }
            }
            let before = g.clone();
            let action_kind = match action {
                Action::OfferDraw => Kind::OfferDraw,
                Action::Rematch => Kind::Rematch,
                _ => Kind::Other,
            };
            let res = match action {
                Action::Join => g.join(player).map(|_| ()),
                Action::Move { uci, .. } => g.play(player, &uci, now),
                Action::Resign => g.resign(player, now),
                Action::Abort => g.abort(player),
                Action::OfferDraw => g.offer_draw(player, now),
                Action::DeclineDraw => g.decline_draw(player),
                Action::Rematch => g.rematch(player).map(|n| new_game = n),
                Action::TakeBack => g.take_back(player),
                Action::Chat { .. } | Action::Typing | Action::Call { .. } | Action::Hint => Ok(()),
            };
            if let Err(e) = res {
                // A failed action may still have ended the game on time.
                if g.status != before.status {
                    self.save_ended(&g)?;
                    drop(g);
                    self.changed(room);
                    self.presence.bump();
                }
                return Err(e);
            }
            if let Some((side, _)) = g.bot {
                let bot = g.player(side).unwrap_or_default();
                match action_kind {
                    // The computer takes a draw only when it's worse off.
                    Kind::OfferDraw if g.draw_offer == Some(side.other()) => {
                        if g.pos.score_for(side) <= -150 {
                            g.offer_draw(bot, now)?;
                        } else {
                            g.decline_draw(bot)?;
                        }
                    }
                    // And always wants a rematch.
                    Kind::Rematch if new_game.is_none() && g.rematch_offer == Some(side.other()) => {
                        new_game = g.rematch(bot)?;
                    }
                    _ => {}
                }
            }
            if let Some(n) = &new_game {
                n.save(&self.db.write())?;
            }
            started_or_ended = g.status != before.status;
            if started_or_ended && g.status == Status::Over {
                self.save_ended(&g)?;
            } else {
                g.save(&self.db.write())?;
            }
            if g.coached().is_some() {
                store::forget_notes_after(&self.db.write(), &g.id, g.pos.moves.len())?;
                if let Some(uci) = review.filter(|_| g.coached() == g.side_of(player)) {
                    reviewing = Some((before.pos, uci));
                }
            }
        }
        if let Some((pos, uci)) = reviewing {
            self.review(room, pos, uci);
        }
        if let Some(n) = new_game {
            let id = n.id.clone();
            let next = Self::wrap(n);
            self.rooms.lock().unwrap().insert(id, next.clone());
            self.bot_turn(&next);
        }
        self.changed(room);
        if started_or_ended {
            self.presence.bump();
        }
        Ok(())
    }

    /// Saves a game that just ended, and counts its best moves for the ranking.
    fn save_ended(&self, g: &Game) -> Result<()> {
        g.save(&self.db.write())?;
        if ladder::counts(g) {
            let (hub, id, moves) = (self.clone(), g.id.clone(), g.pos.moves.clone());
            tokio::spawn(async move { hub.count_best(id, moves).await });
        }
        Ok(())
    }

    /// Finds a finished game's best moves, then shows both players.
    async fn count_best(&self, id: String, moves: Vec<String>) {
        let Ok(_permit) = COUNTING.acquire().await else { return };
        let Ok((white, black)) = tokio::task::spawn_blocking(move || ladder::best_moves(&moves)).await else { return };
        if let Err(e) = ladder::save_best(&self.db.write(), &id, white, black) {
            tracing::error!(error = %e, "saving a game's best moves");
        }
        let room = self.rooms.lock().unwrap().get(&id).cloned();
        if let Some(room) = room {
            let _ = room.tx.send(());
        }
    }

    /// Counts best moves in finished games that haven't been through it, one
    /// after the other: a game that ends meanwhile waits for one at most.
    pub fn count_waiting(&self) -> Result<()> {
        let waiting = ladder::waiting(&self.db.read())?;
        if waiting.is_empty() {
            return Ok(());
        }
        let hub = self.clone();
        tokio::spawn(async move {
            tracing::info!(games = waiting.len(), "counting best moves");
            for id in waiting {
                let game = Game::load(&hub.db.read(), &id);
                match game {
                    Ok(Some(g)) => hub.count_best(id, g.pos.moves).await,
                    Ok(None) => {}
                    Err(e) => tracing::error!(error = %e, %id, "loading a game to count its best moves"),
                }
            }
            tracing::info!("best moves counted");
        });
        Ok(())
    }

    pub fn player_changed(&self, player: i64) {
        for room in self.rooms.lock().unwrap().values() {
            let g = room.game.lock().unwrap();
            if g.side_of(player).is_some() || room.online.lock().unwrap().contains_key(&player) {
                let _ = room.tx.send(());
            }
        }
    }

    fn changed(&self, room: &Arc<Room>) {
        let _ = room.tx.send(());
        self.arm(room);
        self.bot_turn(room);
    }

    /// Has the coach look at a move just played from `pos`, and saves the
    /// note if the move is still on the board by then.
    fn review(&self, room: &Arc<Room>, pos: crate::chess::Position, uci: String) {
        let (hub, room) = (self.clone(), room.clone());
        tokio::spawn(async move {
            let mut line = pos.moves.clone();
            let Ok(Some(note)) = tokio::task::spawn_blocking(move || coach::review(&pos, &uci)).await else { return };
            let g = room.game.lock().unwrap();
            line.push(g.pos.moves.get(note.ply - 1).cloned().unwrap_or_default());
            if g.pos.moves.len() < note.ply || g.pos.moves[..note.ply] != line[..] {
                return; // taken back meanwhile
            }
            if let Err(e) = store::save_note(&hub.db.write(), &g.id, &note) {
                tracing::error!(error = %e, "saving a coach note");
            }
            drop(g);
            let _ = room.tx.send(());
        });
    }

    /// Works out a hint for the coached player's move (once per position).
    fn hint(&self, room: &Arc<Room>, player: i64) -> Result<()> {
        let pos = {
            let g = room.game.lock().unwrap();
            let side = g.side_of(player);
            if side.is_none() || g.coached() != side {
                return Err(oops("Hints are for coached games."));
            }
            if g.status != Status::Active || side != Some(g.pos.turn()) {
                return Err(oops("Hints come on your move."));
            }
            if g.hint.as_ref().is_some_and(|h| h.ply == g.pos.moves.len()) {
                let _ = room.tx.send(());
                return Ok(());
            }
            g.pos.clone()
        };
        let room = room.clone();
        tokio::spawn(async move {
            let moves = pos.moves.clone();
            let Ok(Some(hint)) = tokio::task::spawn_blocking(move || coach::hint(&pos)).await else { return };
            let mut g = room.game.lock().unwrap();
            if g.pos.moves != moves {
                return;
            }
            g.hint = Some(hint);
            drop(g);
            let _ = room.tx.send(());
        });
        Ok(())
    }

    /// On the coached player's turn, grades every move they could make
    /// (off the async threads), so the board can show which are good.
    fn rank(&self, room: &Arc<Room>) {
        let pos = {
            let g = room.game.lock().unwrap();
            let Some(side) = g.coached() else { return };
            if g.status != Status::Active || g.pos.turn() != side {
                return;
            }
            if g.ranks.as_ref().is_some_and(|r| r.ply == g.pos.moves.len()) {
                return;
            }
            let mut ranking = room.ranking.lock().unwrap();
            if ranking.as_ref() == Some(&g.pos.moves) {
                return;
            }
            *ranking = Some(g.pos.moves.clone());
            g.pos.clone()
        };
        let room = room.clone();
        tokio::spawn(async move {
            let moves = pos.moves.clone();
            let ranks = tokio::task::spawn_blocking(move || coach::ranks(&pos)).await.ok().flatten();
            let mut g = room.game.lock().unwrap();
            let mut ranking = room.ranking.lock().unwrap();
            if ranking.as_ref() == Some(&moves) {
                *ranking = None;
            }
            drop(ranking);
            let Some(ranks) = ranks.filter(|_| g.pos.moves == moves) else { return };
            g.ranks = Some(ranks);
            drop(g);
            let _ = room.tx.send(());
        });
    }

    /// If it's the computer's move, thinks (off the async threads) and plays
    /// it, unless the game moved on in the meantime.
    fn bot_turn(&self, room: &Arc<Room>) {
        let (side, level, bot, pos) = {
            let g = room.game.lock().unwrap();
            let Some((side, level)) = g.bot else { return };
            if g.status != Status::Active || g.pos.turn() != side {
                drop(g);
                self.rank(room);
                return;
            }
            (side, level, g.player(side).unwrap_or_default(), g.pos.clone())
        };
        let (hub, room) = (self.clone(), room.clone());
        tokio::spawn(async move {
            let started = std::time::Instant::now();
            let line = pos.moves.clone();
            let Ok(Some(uci)) = tokio::task::spawn_blocking(move || pos.engine_move(level)).await else { return };
            // Don't answer instantly: a beat feels like a player.
            let beat = std::time::Duration::from_millis(450);
            if let Some(rest) = beat.checked_sub(started.elapsed()) {
                tokio::time::sleep(rest).await;
            }
            let played = {
                let mut g = room.game.lock().unwrap();
                if g.pos.moves != line || g.pos.turn() != side || g.status != Status::Active {
                    return;
                }
                match g.play(bot, &uci, now_ms()) {
                    Ok(()) => g.save(&hub.db.write()).map_err(|e| tracing::error!(error = %e, "saving the computer's move")).is_ok(),
                    Err(e) => {
                        tracing::error!(error = %e, %uci, "the computer's move was refused");
                        false
                    }
                }
            };
            if played {
                hub.changed(&room);
            }
        });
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
                    if let Err(e) = hub.save_ended(&g) {
                        tracing::error!(error = %e, "saving a flagged game");
                    }
                }
                flagged
            };
            if flagged {
                let _ = room.tx.send(());
                hub.presence.bump();
            } else {
                hub.arm(&room);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::TimeControl;

    #[tokio::test]
    async fn sent_again_counts_once() {
        let db = Db::temp();
        let hub = Hub::new(db.clone(), Presence::default());
        let (a, b) = {
            let c = db.write();
            (players::create_guest(&c).unwrap().0.id, players::create_guest(&c).unwrap().0.id)
        };
        let mut g = Game::new(a, Side::White, None);
        g.join(b).unwrap();
        let room = hub.create(g).unwrap();
        let mv = |uci: &str, ply| Action::Move { uci: uci.into(), ply: Some(ply) };
        let moves = || room.game.lock().unwrap().pos.moves.clone();
        hub.act(&room, a, mv("g1f3", 0)).unwrap();
        hub.act(&room, a, mv("g1f3", 0)).unwrap();
        hub.act(&room, b, mv("g8f6", 1)).unwrap();
        // Late, after the reply, when it's legal to move that side again.
        hub.act(&room, a, mv("g1f3", 0)).unwrap();
        assert!(hub.act(&room, a, mv("e2e4", 0)).is_err(), "made in an older position");
        assert!(hub.act(&room, b, mv("g1f3", 0)).is_err(), "someone else's move");
        assert_eq!(moves(), ["g1f3", "g8f6"]);

        let say = |key: &str| Action::Chat { text: "hi".into(), key: Some(key.into()) };
        for key in ["k1", "k1", "k2"] {
            hub.act(&room, a, say(key)).unwrap();
        }
        hub.act(&room, b, say("k1")).unwrap();
        assert_eq!(hub.view(&room, Some(a))["chat"].as_array().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn flag_falls_on_its_own() {
        let db = Db::temp();
        let hub = Hub::new(db.clone(), Presence::default());
        let (a, b) = {
            let c = db.write();
            (players::create_guest(&c).unwrap().0.id, players::create_guest(&c).unwrap().0.id)
        };
        let mut g = Game::new(a, Side::White, Some(TimeControl { base_ms: 150, inc_ms: 0 }));
        g.join(b).unwrap();
        let room = hub.create(g).unwrap();
        let mut rx = room.tx.subscribe();
        hub.act(&room, a, Action::Move { uci: "e2e4".into(), ply: None }).unwrap();
        hub.act(&room, b, Action::Move { uci: "e7e5".into(), ply: None }).unwrap();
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

    #[tokio::test]
    async fn the_computer_answers_and_rematches() {
        let db = Db::temp();
        let hub = Hub::new(db.clone(), Presence::default());
        let (me, bot) = {
            let c = db.write();
            (players::create_guest(&c).unwrap().0.id, players::bot(&c, 2).unwrap())
        };
        assert_eq!(players::bot(&db.write(), 2).unwrap(), bot, "one player per level");
        // The computer has white, so it opens on its own.
        let mut g = Game::new(me, Side::Black, None);
        g.join(bot).unwrap();
        g.bot = Some((Side::White, 2));
        let room = hub.create(g).unwrap();
        let mut rx = room.tx.subscribe();
        let wait_for = |plies: usize| {
            let room = room.clone();
            async move {
                while room.game.lock().unwrap().pos.moves.len() < plies {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), wait_for(1)).await.expect("computer opened");
        let reply = room.game.lock().unwrap().pos.legal_moves()[0].clone();
        hub.act(&room, me, Action::Move { uci: reply, ply: None }).unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), wait_for(3)).await.expect("computer answered");
        let _ = rx.try_recv();
        // Loaded again from the database, it still knows who the computer is.
        let id = room.game.lock().unwrap().id.clone();
        let saved = Game::load(&db.read(), &id).unwrap().unwrap();
        assert_eq!(saved.bot, Some((Side::White, 2)));
        assert_eq!(hub.view(&room, Some(me))["white"]["bot"], true);
        // Draws: it declines while it isn't losing.
        hub.act(&room, me, Action::OfferDraw).unwrap();
        assert_eq!(room.game.lock().unwrap().draw_offer, None);
        hub.act(&room, me, Action::Resign).unwrap();
        hub.act(&room, me, Action::Rematch).unwrap();
        let next = room.game.lock().unwrap().rematch_id.clone().expect("rematch made at once");
        let n = hub.room(&next).unwrap().unwrap();
        assert_eq!(n.game.lock().unwrap().bot, Some((Side::Black, 2)));
        assert_eq!(n.game.lock().unwrap().white, Some(me));
    }

    #[tokio::test]
    async fn the_coach_reviews_hints_and_takes_back() {
        let db = Db::temp();
        let hub = Hub::new(db.clone(), Presence::default());
        let (me, bot) = {
            let c = db.write();
            (players::create_guest(&c).unwrap().0.id, players::bot(&c, 1).unwrap())
        };
        let mut g = Game::new(me, Side::White, None);
        g.join(bot).unwrap();
        g.bot = Some((Side::Black, 1));
        g.coach = true;
        let room = hub.create(g).unwrap();
        let until = |f: Box<dyn Fn(&Value) -> bool + Send>| {
            let (hub, room) = (hub.clone(), room.clone());
            async move {
                tokio::time::timeout(std::time::Duration::from_secs(10), async {
                    loop {
                        if f(&hub.view(&room, Some(me))) {
                            break;
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
                    }
                })
                .await
                .expect("in time")
            }
        };
        // On your turn the coach grades every move.
        until(Box::new(|v| v["ranks"]["ply"] == 0 && v["ranks"]["moves"]["e2e4"].is_u64())).await;
        assert!(hub.view(&room, None)["ranks"].is_null(), "only for the coached player");
        hub.act(&room, me, Action::Move { uci: "e2e4".into(), ply: None }).unwrap();
        until(Box::new(|v| v["ranks"]["ply"] == 2)).await;
        until(Box::new(|v| v["notes"].as_array().unwrap().len() == 1 && v["moves"].as_array().unwrap().len() == 2)).await;
        let v = hub.view(&room, Some(me));
        assert_eq!(v["coached"], true);
        assert_eq!(v["notes"][0]["ply"], 1);
        assert!(hub.view(&room, None)["notes"].as_array().unwrap().is_empty(), "only for the coached player");
        hub.act(&room, me, Action::Hint).unwrap();
        until(Box::new(|v| v["hint"]["san"].is_string())).await;
        hub.act(&room, me, Action::TakeBack).unwrap();
        let v = hub.view(&room, Some(me));
        assert_eq!(v["moves"].as_array().unwrap().len(), 0);
        assert!(v["notes"].as_array().unwrap().is_empty());
        assert!(v["hint"].is_null());
        until(Box::new(|v| v["ranks"]["ply"] == 0)).await;
        assert!(Game::load(&db.read(), room.game.lock().unwrap().id.as_str()).unwrap().unwrap().coach);
    }
}

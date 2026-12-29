//! Who's around right now. Every open page keeps a "live" socket (`/live`);
//! while it's open, that player counts as online.
//!
//! The pulse ticks whenever something the live view shows may have changed:
//! someone came or went, a friend request, an invite, a game starting or
//! ending. Each live socket wakes on it and sends its page a fresh view.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use tokio::sync::watch;

#[derive(Clone)]
pub struct Presence {
    /// Open pages per player.
    pages: Arc<Mutex<HashMap<i64, usize>>>,
    pulse: Arc<watch::Sender<u64>>,
}

impl Default for Presence {
    fn default() -> Presence {
        Presence { pages: Arc::default(), pulse: Arc::new(watch::channel(0).0) }
    }
}

impl Presence {
    pub fn bump(&self) {
        self.pulse.send_modify(|n| *n = n.wrapping_add(1));
    }

    pub fn subscribe(&self) -> watch::Receiver<u64> {
        self.pulse.subscribe()
    }

    /// A page opened. The player is online until the last `Here` is dropped.
    pub fn arrive(&self, player: i64) -> Here {
        *self.pages.lock().unwrap().entry(player).or_default() += 1;
        self.bump();
        Here { presence: self.clone(), player }
    }

    pub fn online(&self, player: i64) -> bool {
        self.pages.lock().unwrap().contains_key(&player)
    }
}

pub struct Here {
    presence: Presence,
    player: i64,
}

impl Drop for Here {
    fn drop(&mut self) {
        let mut pages = self.presence.pages.lock().unwrap();
        if let Some(n) = pages.get_mut(&self.player) {
            *n -= 1;
            if *n == 0 {
                pages.remove(&self.player);
            }
        }
        drop(pages);
        self.presence.bump();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn online_until_the_last_page_closes() {
        let p = Presence::default();
        let mut rx = p.subscribe();
        let (one, two) = (p.arrive(7), p.arrive(7));
        assert!(p.online(7) && !p.online(8));
        drop(one);
        assert!(p.online(7));
        rx.borrow_and_update();
        drop(two);
        assert!(!p.online(7));
        assert!(rx.has_changed().unwrap(), "leaving wakes the live sockets");
    }
}

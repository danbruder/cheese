use crate::boards::Boards;
use crate::db::Db;
use crate::hub::Hub;
use crate::limits::Limits;
use crate::piper::Piper;
use crate::presence::Presence;

#[derive(Clone)]
pub struct App {
    pub db: Db,
    pub hub: Hub,
    pub boards: Boards,
    pub presence: Presence,
    pub limits: Limits,
    /// Video calls, when there's a Piper to make them with.
    pub piper: Option<Piper>,
    /// Cookies get `Secure` everywhere but local dev over http.
    pub secure_cookies: bool,
}

impl App {
    pub fn new(db: Db, piper: Option<Piper>, secure_cookies: bool) -> App {
        let presence = Presence::default();
        App { hub: Hub::new(db.clone(), presence.clone()), boards: Boards::new(db.clone(), presence.clone()), db, presence, limits: Limits::default(), piper, secure_cookies }
    }

    /// A player renamed themselves: refresh the games they're in
    /// and their friends' lists.
    pub fn hub_rename(&self, player: i64) {
        self.hub.player_changed(player);
        self.boards.player_changed(player);
        self.presence.bump();
    }
}

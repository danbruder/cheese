use crate::db::Db;
use crate::hub::Hub;

#[derive(Clone)]
pub struct App {
    pub db: Db,
    pub hub: Hub,
    /// Cookies get `Secure` everywhere but local dev over http.
    pub secure_cookies: bool,
}

impl App {
    pub fn new(db: Db, secure_cookies: bool) -> App {
        App { hub: Hub::new(db.clone()), db, secure_cookies }
    }

    /// A player renamed themselves: refresh the games they're in.
    pub fn hub_rename(&self, player: i64) {
        self.hub.player_changed(player);
    }
}

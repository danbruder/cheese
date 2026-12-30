//! Video calls between a game's players and whoever's watching, by Piper
//! (github.com/danbruder/piper, docs/embedding.md). The page shows the call
//! with Piper's `embed.js`; all we do is sign a ticket for each person who
//! wants in. Piper has the same key, so the servers never talk.

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use serde_json::json;
use sha2::Sha256;

/// What Piper calls us: its setting for us is `EMBED_CHEESE`.
const APP: &str = "cheese";
/// Tickets are used at once.
const TTL_SECS: i64 = 60;

#[derive(Clone)]
pub struct Piper {
    /// Where Piper is, like `https://piper.example`.
    pub url: String,
    pub key: String,
}

impl Piper {
    pub fn ticket(&self, call: &str, player: i64, name: &str) -> String {
        let b64 = |b: &[u8]| URL_SAFE_NO_PAD.encode(b);
        let exp = crate::db::now_ms() / 1000 + TTL_SECS;
        let claims = json!({ "iss": APP, "room": call, "sub": player.to_string(), "name": name, "exp": exp });
        let body = format!("{}.{}", b64(br#"{"alg":"HS256","typ":"JWT"}"#), b64(claims.to_string().as_bytes()));
        let mut mac = Hmac::<Sha256>::new_from_slice(self.key.as_bytes()).expect("hmac takes any key");
        mac.update(body.as_bytes());
        format!("{body}.{}", b64(&mac.finalize().into_bytes()))
    }
}

//! What the shared modules (`../src/*.rs`) expect from `crate::util`, for
//! the browser: errors meant for people, randomness and a clock. In wasm the
//! page provides `now_ms` and `random` (Date.now and Math.random).

use std::time::Duration;

#[derive(Debug)]
pub struct UserError(pub String);

impl std::fmt::Display for UserError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UserError {}

pub fn oops(msg: impl Into<String>) -> anyhow::Error {
    UserError(msg.into()).into()
}

#[cfg(target_arch = "wasm32")]
mod host {
    #[link(wasm_import_module = "env")]
    extern "C" {
        fn now_ms() -> f64;
        fn random() -> f64;
    }
    pub fn now() -> f64 {
        unsafe { now_ms() }
    }
    pub fn rand() -> f64 {
        unsafe { random() }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod host {
    use std::cell::Cell;
    use std::time::{SystemTime, UNIX_EPOCH};
    pub fn now() -> f64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs_f64() * 1000.0
    }
    thread_local!(static SEED: Cell<u64> = Cell::new(now() as u64 | 1));
    pub fn rand() -> f64 {
        SEED.with(|s| {
            let mut x = s.get();
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            s.set(x);
            (x >> 11) as f64 / (1u64 << 53) as f64
        })
    }
}

pub fn now_ms() -> i64 {
    host::now() as i64
}

pub fn random_u32() -> u32 {
    (host::rand() * 4_294_967_296.0) as u32
}

const ALPHABET: &[u8] = b"23456789abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ";

pub fn token(n: usize) -> String {
    (0..n).map(|_| ALPHABET[random_u32() as usize % ALPHABET.len()] as char).collect()
}

/// A point in time, in milliseconds (std's Instant panics in wasm).
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub struct Instant(f64);

impl Instant {
    pub fn now() -> Instant {
        Instant(host::now())
    }
}

impl std::ops::Add<Duration> for Instant {
    type Output = Instant;
    fn add(self, d: Duration) -> Instant {
        Instant(self.0 + d.as_secs_f64() * 1000.0)
    }
}

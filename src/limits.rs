//! Slowing down password guessing and spam, as jumpy does it: how often each
//! IP or name may do a thing. In memory, so it resets on deploy.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::HeaderMap;

/// Up to `burst` at once, refilling to `burst` over `per`.
#[derive(Clone, Copy)]
pub struct Rule {
    burst: f64,
    per: Duration,
}

impl Rule {
    const fn new(burst: u32, per_secs: u64) -> Rule {
        Rule { burst: burst as f64, per: Duration::from_secs(per_secs) }
    }
}

/// Signing in, per IP.
pub const LOGIN_IP: Rule = Rule::new(20, 600);
/// Wrong passwords for one name, from anywhere.
pub const LOGIN_NAME: Rule = Rule::new(10, 900);
/// Claiming names, per IP.
pub const CLAIM: Rule = Rule::new(10, 3600);
/// Looking up names (as you type), per IP.
pub const SEARCH: Rule = Rule::new(120, 60);
/// Friend requests by name, per IP.
pub const ASK: Rule = Rule::new(20, 600);
/// Chat messages, per player.
pub const CHAT: Rule = Rule::new(20, 30);

#[derive(Clone, Copy)]
struct Bucket {
    left: f64,
    at: Instant,
}

impl Bucket {
    fn now(self, rule: Rule) -> f64 {
        (self.left + self.at.elapsed().as_secs_f64() / rule.per.as_secs_f64() * rule.burst).min(rule.burst)
    }
}

type Buckets = HashMap<(&'static str, String), (Rule, Bucket)>;

#[derive(Clone, Default)]
pub struct Limits(Arc<Mutex<Buckets>>);

impl Limits {
    /// Spends one of `rule` for `key` under `what`. False means slow down.
    pub fn take(&self, what: &'static str, key: &str, rule: Rule) -> bool {
        let mut all = self.0.lock().unwrap();
        if all.len() > 5000 {
            // Full ones act the same as new ones.
            all.retain(|_, (r, b)| b.now(*r) < r.burst);
        }
        let (_, b) = all.entry((what, key.to_string())).or_insert((rule, Bucket { left: rule.burst, at: Instant::now() }));
        let left = b.now(rule);
        let ok = left >= 1.0;
        *b = Bucket { left: if ok { left - 1.0 } else { left }, at: Instant::now() };
        ok
    }

    /// Whether `key` has any of `rule` left, without spending it.
    pub fn has(&self, what: &'static str, key: &str, rule: Rule) -> bool {
        self.0.lock().unwrap().get(&(what, key.to_string())).is_none_or(|(_, b)| b.now(rule) >= 1.0)
    }
}

/// Who's asking. Caddy (litehouse's proxy) puts the address it saw last in
/// `X-Forwarded-For`; only that one can't be made up by the caller.
pub fn client_ip(headers: &HeaderMap) -> String {
    headers
        .get_all("x-forwarded-for")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "direct".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_out_per_key() {
        let l = Limits::default();
        let rule = Rule::new(3, 3600);
        assert!((0..3).all(|_| l.take("t", "a", rule)));
        assert!(!l.has("t", "a", rule) && !l.take("t", "a", rule));
        assert!(l.has("t", "b", rule) && l.take("t", "b", rule));
    }

    #[test]
    fn the_last_forwarded_address_counts() {
        let mut h = HeaderMap::new();
        assert_eq!(client_ip(&h), "direct");
        h.insert("x-forwarded-for", "6.6.6.6, 1.2.3.4".parse().unwrap());
        assert_eq!(client_ip(&h), "1.2.3.4");
    }
}

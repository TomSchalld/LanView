//! Pairing PIN + session tokens.
//!
//! * A 6-digit PIN is shown on the host. It is single-use, expires after
//!   `ttl`, and is burned after `MAX_ATTEMPTS` wrong guesses *in total* (not per
//!   client), so brute-forcing a 1-in-a-million PIN is not practical.
//! * A successful pairing yields a random session token for reconnects.
//!   Tokens live in memory only; restarting the host invalidates them.

use std::{
    collections::HashMap,
    sync::Mutex,
    time::{Duration, Instant},
};

use rand::RngExt;

const MAX_ATTEMPTS: u32 = 5;
const DEFAULT_TOKEN_TTL: Duration = Duration::from_secs(30 * 60);

struct Pin {
    value: String,
    expires: Instant,
    failures: u32,
}

pub struct Auth {
    ttl: Duration,
    token_ttl: Duration,
    inner: Mutex<Inner>,
}

struct Inner {
    pin: Pin,
    /// token -> expiry. Sliding: refreshed on each successful use and when a session ends.
    tokens: HashMap<String, Instant>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PairError {
    BadCredentials,
}

impl Auth {
    pub fn new(ttl: Duration) -> Self {
        Self { ttl, token_ttl: DEFAULT_TOKEN_TTL, inner: Mutex::new(Inner { pin: new_pin(ttl), tokens: HashMap::new() }) }
    }

    /// How long a session token stays valid after its last use / disconnect.
    pub fn with_token_ttl(mut self, d: Duration) -> Self {
        self.token_ttl = d;
        self
    }

    /// Extend a token's validity (call when its session ends, so the reconnect window starts then).
    pub fn touch(&self, token: &str) {
        let mut g = self.inner.lock().unwrap();
        if let Some(e) = g.tokens.get_mut(token) {
            *e = Instant::now() + self.token_ttl;
        }
    }

    /// Current PIN, rotating first if it has expired or been burned.
    /// Returns `(pin, true)` when a fresh one was generated (caller should show it).
    pub fn current_pin(&self) -> (String, bool) {
        let mut g = self.inner.lock().unwrap();
        let rotated = g.pin.expires <= Instant::now() || g.pin.failures >= MAX_ATTEMPTS;
        if rotated {
            g.pin = new_pin(self.ttl);
        }
        (g.pin.value.clone(), rotated)
    }

    /// Discard the current PIN and generate a fresh one (menu "New PIN").
    pub fn rotate_pin(&self) -> String {
        let mut g = self.inner.lock().unwrap();
        g.pin = new_pin(self.ttl);
        g.pin.value.clone()
    }

    /// Validate a Hello. On success returns a session token.
    pub fn authenticate(&self, pin: Option<&str>, token: Option<&str>) -> Result<String, PairError> {
        let mut g = self.inner.lock().unwrap();
        if let Some(t) = token {
            let now = Instant::now();
            g.tokens.retain(|_, exp| *exp > now);
            // Constant-time compare against every live token (no early exit on a prefix match).
            let known = g.tokens.keys().fold(None, |hit: Option<String>, k| if ct_eq(k, t) { Some(k.clone()) } else { hit });
            if let Some(k) = known {
                g.tokens.insert(k, now + self.token_ttl);
                return Ok(t.to_string());
            }
        }
        if let Some(p) = pin {
            let live = g.pin.expires > Instant::now() && g.pin.failures < MAX_ATTEMPTS;
            if live && ct_eq(&g.pin.value, p) {
                g.pin = new_pin(Duration::ZERO); // burn: single use
                let token = random_hex(32);
                let exp = Instant::now() + self.token_ttl;
                g.tokens.insert(token.clone(), exp);
                return Ok(token);
            }
            g.pin.failures += 1;
        }
        Err(PairError::BadCredentials)
    }
}

fn new_pin(ttl: Duration) -> Pin {
    let n: u32 = rand::rng().random_range(0..1_000_000);
    Pin { value: format!("{n:06}"), expires: Instant::now() + ttl, failures: 0 }
}

fn random_hex(bytes: usize) -> String {
    let mut rng = rand::rng();
    (0..bytes).map(|_| format!("{:02x}", rng.random::<u8>())).collect()
}

/// Constant-time string comparison.
fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut diff = (a.len() != b.len()) as u8;
    for i in 0..a.len().max(b.len()) {
        diff |= a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0);
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pin_is_single_use_and_yields_working_token() {
        let a = Auth::new(Duration::from_secs(60));
        let (pin, _) = a.current_pin();
        let tok = a.authenticate(Some(&pin), None).unwrap();
        assert_eq!(a.authenticate(Some(&pin), None), Err(PairError::BadCredentials));
        assert_eq!(a.authenticate(None, Some(&tok)).unwrap(), tok);
    }

    #[test]
    fn pin_burns_after_max_failures() {
        let a = Auth::new(Duration::from_secs(60));
        let (pin, _) = a.current_pin();
        let wrong = if pin == "000000" { "000001" } else { "000000" };
        for _ in 0..MAX_ATTEMPTS {
            assert!(a.authenticate(Some(wrong), None).is_err());
        }
        assert!(a.authenticate(Some(&pin), None).is_err(), "right PIN rejected once burned");
        let (new, rotated) = a.current_pin();
        assert!(rotated);
        assert!(a.authenticate(Some(&new), None).is_ok());
    }

    #[test]
    fn expired_pin_rejected() {
        let a = Auth::new(Duration::ZERO);
        let (pin, _) = a.current_pin();
        assert!(a.authenticate(Some(&pin), None).is_err());
    }

    #[test]
    fn expired_token_rejected_and_use_refreshes() {
        let a = Auth::new(Duration::from_secs(60));
        let (pin, _) = a.current_pin();
        let t = a.authenticate(Some(&pin), None).unwrap();
        assert!(a.authenticate(None, Some(&t)).is_ok());
        let a = Auth::new(Duration::from_secs(60)).with_token_ttl(Duration::ZERO);
        let (pin, _) = a.current_pin();
        let t = a.authenticate(Some(&pin), None).unwrap();
        assert!(a.authenticate(None, Some(&t)).is_err());
    }

    #[test]
    fn bad_token_rejected() {
        let a = Auth::new(Duration::from_secs(60));
        assert!(a.authenticate(None, Some("nope")).is_err());
    }
}

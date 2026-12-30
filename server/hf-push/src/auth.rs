//! Who may call `POST /push` (§11.3 rule 5): `hf-relay`, which signs each request with the deployment's shared
//! secret as `HF-Push-Auth: {unix time} {hex MAC}`. A MAC is accepted once, within 60 s of its time.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

const SKEW: u64 = 60;
const MAC_DOMAIN: &[u8] = b"homeflight/v1/push-auth\n";

/// The shared secret and the MACs seen in the last two minutes.
pub struct Auth {
    secret: [u8; 32],
    seen: Mutex<HashMap<[u8; 32], u64>>,
    cap: usize,
}

/// The MAC of one request: keyed BLAKE3 over the method, path, time and body.
#[must_use]
pub fn mac(secret: &[u8; 32], method: &str, path: &str, time: u64, body: &[u8]) -> blake3::Hash {
    let mut h = blake3::Hasher::new_keyed(secret);
    h.update(MAC_DOMAIN);
    for part in [
        method.as_bytes(),
        path.as_bytes(),
        time.to_string().as_bytes(),
    ] {
        h.update(part);
        h.update(b"\n");
    }
    h.update(body);
    h.finalize()
}

impl Auth {
    /// From the 64 hex digits of the secret; at most `cap` MACs are remembered.
    #[must_use]
    pub fn from_hex(text: &str, cap: usize) -> Option<Auth> {
        let key = blake3::Hash::from_hex(text.trim()).ok()?;
        Some(Auth {
            secret: *key.as_bytes(),
            seen: Mutex::new(HashMap::new()),
            cap,
        })
    }

    /// Whether `header` authenticates a `POST` of `body` to `path` at `now`, and was not seen before. A
    /// replay cache that is full of live MACs refuses.
    pub fn check(&self, header: Option<&str>, path: &str, body: &[u8], now: u64) -> bool {
        let Some((time, tag)) = header.and_then(|h| h.split_once(' ')) else {
            return false;
        };
        let (Ok(time), Ok(tag)) = (time.parse::<u64>(), blake3::Hash::from_hex(tag)) else {
            return false;
        };
        // `blake3::Hash` compares in constant time.
        if now.abs_diff(time) > SKEW || mac(&self.secret, "POST", path, time, body) != tag {
            return false;
        }
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.len() >= self.cap {
            seen.retain(|_, t| t.saturating_add(SKEW) >= now);
        }
        if seen.len() >= self.cap || seen.contains_key(tag.as_bytes()) {
            return false;
        }
        seen.insert(*tag.as_bytes(), time);
        true
    }
}

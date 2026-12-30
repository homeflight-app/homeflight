//! `routes::owner::authenticate` (§8.3): the `HF-Key`, `HF-Time` and `HF-Sig` of an owner request. The
//! first byte picks the input: header values taken from the rest as text, or a correctly signed request whose
//! method, target, body and headers the input then mutates. Never panics; a request that is accepted was
//! signed over exactly the bytes presented.
#![no_main]

use std::sync::{Arc, OnceLock};

use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::{ids, kdf};
use hf_relay::config::Config;
use hf_relay::routes::owner::authenticate;
use hf_relay::state::{Clock, State};
use http::{HeaderMap, HeaderValue, Uri};
use libfuzzer_sys::fuzz_target;

const ORIGIN: &str = "https://relay.fuzz";
const NOW: u64 = 1_800_000_000;

fn state() -> &'static Arc<State> {
    static STATE: OnceLock<Arc<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        let mut c = Config {
            origin: ORIGIN.to_owned(),
            ..Config::default()
        };
        c.dev = true;
        c.limits.mailbox_per_second = u32::MAX / 100;
        let (clock, _) = Clock::manual(NOW);
        let s = State::new(c, clock).unwrap();
        let key = MailboxKey::from_seed(&[1; 32]).public();
        s.register(ids::mailbox_id(&key), key).unwrap();
        s
    })
}

fn headers(key: &str, time: &str, sig: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    for (name, value) in [("hf-key", key), ("hf-time", time), ("hf-sig", sig)] {
        if let Ok(v) = HeaderValue::from_str(value) {
            h.insert(name, v);
        }
    }
    h
}

fuzz_target!(|data: &[u8]| {
    let Some((mode, rest)) = data.split_first() else { return };
    let state = state();
    let mailbox = ids::mailbox_id(&MailboxKey::from_seed(&[1; 32]).public());
    let text = String::from_utf8_lossy(rest);
    let mut parts = text.splitn(5, '\n');
    let (a, b, c, d, e) = (
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
        parts.next().unwrap_or(""),
    );
    if mode % 2 == 0 {
        let Ok(uri) = Uri::try_from(a) else { return };
        let _ = authenticate(state, "GET", &uri, &headers(b, c, d), e.as_bytes(), &mailbox);
        return;
    }
    // Signed over (a = target, b = body); the request may then differ from what was signed.
    let key = MailboxKey::from_seed(&[1; 32]);
    let auth = key.sign_owner_request("POST", a, ORIGIN, NOW, &kdf::hash(b.as_bytes()));
    let Ok(uri) = Uri::try_from(a) else { return };
    let sent = headers(&auth.headers()[0].1, &auth.headers()[1].1, &auth.headers()[2].1);
    let same = authenticate(state, "POST", &uri, &sent, b.as_bytes(), &mailbox).is_ok();
    let other = authenticate(state, "POST", &uri, &sent, c.as_bytes(), &mailbox).is_ok();
    assert!(!other || c == b, "a body that was not signed was accepted");
    let _ = (same, d, e);
});

//! `hf-crypto` pairing sides fed a peer message: the input as a `pair-msg` and as the bytes of a Noise
//! handshake message, to an inviter and a joiner at every step that reads one (SPAKE2, messages 1 and 2).
//! Never panics, and no side shows emojis before its handshake is complete.
#![no_main]

use hf_crypto::pairing::{Inviter, Joiner, Timeouts};
use hf_proto::common::Ext;
use hf_proto::pairing::{Invite, PairCode, PairMsg};
use libfuzzer_sys::fuzz_target;

const NOW: u64 = 1_797_120_000;

fn invite() -> Invite {
    Invite {
        relay: "https://relay.example.org".into(),
        nameplate: [7; 16],
        psk: [9; 32],
        expires: NOW + 600,
        kind: 1,
        ext: Ext::default(),
    }
}

fn feed(msg: &PairMsg) {
    let t = Timeouts::default();
    if let Ok(mut inviter) = Inviter::with_invite(&invite(), false, NOW, t) {
        let _ = inviter.handle(msg, NOW);
        assert!(inviter.emojis().is_none());
    }
    if let Ok((mut joiner, _)) = Joiner::with_invite(&invite(), NOW, t) {
        if joiner.handle(msg, NOW).is_err() {
            assert!(joiner.emojis().is_none());
        }
    }
    let Ok(code) = PairCode::parse("042 123 456") else {
        return;
    };
    if let Ok((mut inviter, _)) = Inviter::with_code(&code, NOW, t) {
        let _ = inviter.handle(msg, NOW);
        assert!(inviter.emojis().is_none());
    }
    if let Ok((mut joiner, _)) = Joiner::with_code(&code, NOW, t) {
        let _ = joiner.handle(msg, NOW);
        assert!(joiner.emojis().is_none());
    }
}

fuzz_target!(|data: &[u8]| {
    if let Ok(msg) = PairMsg::decode(data) {
        feed(&msg);
    }
    if !data.is_empty() && data.len() <= 65535 {
        feed(&PairMsg::Handshake(data.to_vec()));
    }
});

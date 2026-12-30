//! What the pairing tests share: an invite, the honest handshake, and raw Noise parties as an attacker
//! would run them.

#![allow(dead_code)]

use hf_crypto::pairing::{Inviter, Joiner, Timeouts};
use hf_proto::common::Ext;
use hf_proto::pairing::{Invite, NOISE_PROTOCOL, PairMsg, prologue};

use crate::support::items::NOW;

pub const T: Timeouts = Timeouts {
    channel: 600,
    step: 60,
};

pub fn invite() -> Invite {
    Invite {
        relay: "https://relay.example.org".into(),
        nameplate: [7; 16],
        psk: [9; 32],
        expires: NOW + 600,
        kind: 1,
        ext: Ext::default(),
    }
}

/// A fresh inviter and joiner on `invite()`, and the joiner's message 1.
pub fn parties() -> (Inviter, Joiner, PairMsg) {
    let inviter = Inviter::with_invite(&invite(), false, NOW, T).unwrap();
    let (joiner, first) = Joiner::with_invite(&invite(), NOW, T).unwrap();
    (inviter, joiner, first)
}

/// Runs the handshake from the joiner's message 1 to the end and returns messages 2 and 3.
pub fn handshake(
    inviter: &mut Inviter,
    joiner: &mut Joiner,
    first: &PairMsg,
) -> (PairMsg, PairMsg) {
    let second = inviter.handle(first, NOW).unwrap().unwrap();
    assert!(inviter.emojis().is_none() && joiner.emojis().is_none());
    let third = joiner.handle(&second, NOW).unwrap().unwrap();
    assert!(inviter.emojis().is_none(), "emojis before message 3");
    assert_eq!(inviter.handle(&third, NOW).unwrap(), None);
    (second, third)
}

/// The inviter's first transport message, which confirms it to the joiner.
pub fn confirm(inviter: &mut Inviter, joiner: &mut Joiner) {
    let to_joiner = inviter.encrypt(b"pair-payload", NOW).unwrap();
    assert_eq!(joiner.decrypt(&to_joiner, NOW).unwrap(), b"pair-payload");
}

pub fn bytes(msg: &PairMsg) -> &[u8] {
    match msg {
        PairMsg::Spake2(b) => b,
        PairMsg::Handshake(b) | PairMsg::Transport(b) => b,
    }
}

pub fn noise_key() -> snow::Keypair {
    snow::Builder::new(NOISE_PROTOCOL.parse().unwrap())
        .generate_keypair()
        .unwrap()
}

/// A raw Noise party on `channel` with `psk`.
pub fn raw(psk: &[u8; 32], channel: &str, initiator: bool) -> snow::HandshakeState {
    let p = prologue(channel);
    let key = noise_key();
    let b = snow::Builder::new(NOISE_PROTOCOL.parse().unwrap())
        .prologue(&p)
        .unwrap()
        .psk(3, psk)
        .unwrap()
        .local_private_key(&key.private)
        .unwrap();
    if initiator {
        b.build_initiator().unwrap()
    } else {
        b.build_responder().unwrap()
    }
}

/// A raw initiator on the invite's channel with a given static key.
pub fn raw_initiator(psk: &[u8; 32], key: &snow::Keypair) -> snow::HandshakeState {
    let p = prologue(&invite().channel());
    snow::Builder::new(NOISE_PROTOCOL.parse().unwrap())
        .prologue(&p)
        .unwrap()
        .psk(3, psk)
        .unwrap()
        .local_private_key(&key.private)
        .unwrap()
        .build_initiator()
        .unwrap()
}

pub fn write(hs: &mut snow::HandshakeState, payload: &[u8]) -> PairMsg {
    let mut buf = vec![0; 65535];
    let n = hs.write_message(payload, &mut buf).unwrap();
    PairMsg::Handshake(buf[..n].to_vec())
}

pub fn read(hs: &mut snow::HandshakeState, msg: &PairMsg) -> Result<Vec<u8>, snow::Error> {
    let mut buf = vec![0; 65535];
    let n = hs.read_message(bytes(msg), &mut buf)?;
    Ok(buf[..n].to_vec())
}

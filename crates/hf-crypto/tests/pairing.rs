//! Pairing (wire.md §9.3 to §9.7): the commitment and binding vectors, two in-memory parties paired by
//! invite and by code, the message lengths, key confirmation on the joiner, the session's binding, a used
//! invite, a wrong code, and timeouts. Attacks on the handshake are in `pairing_rejects.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod pairing_common;
mod support;

use hf_crypto::Error;
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::pairing::{Inviter, Joiner, Timeouts, commitment, verify_binding_raw};
use hf_crypto::verify;
use hf_proto::pairing::{EMOJI_CONTEXT, EMOJIS, PairCode, PairMsg, PairPayload, Role};
use pairing_common::{T, bytes, confirm, handshake, invite, parties};
use support::items::NOW;
use support::{arr, cbor, find, unhex};

fn assert_paired(inviter: &mut Inviter, joiner: &mut Joiner) {
    // The joiner has no `h` until the inviter's first transport message decrypts.
    assert!(joiner.handshake_hash().is_none() && joiner.emojis().is_none());
    confirm(inviter, joiner);
    let h = inviter.handshake_hash().unwrap();
    assert_eq!(joiner.handshake_hash(), Some(h));
    assert_eq!(inviter.emojis(), joiner.emojis());
    // The emojis are the first 24 bits of derive_key(emoji, h), as 6-bit indexes (§9.6).
    let e = blake3::derive_key(EMOJI_CONTEXT, &h);
    let bits = u32::from_be_bytes([0, e[0], e[1], e[2]]);
    let expect = [18, 12, 6, 0].map(|s| EMOJIS[((bits >> s) & 63) as usize]);
    assert_eq!(inviter.emojis(), Some(expect));
    let to_inviter = joiner.encrypt(b"pair-done", NOW).unwrap();
    assert_eq!(inviter.decrypt(&to_inviter, NOW).unwrap(), b"pair-done");
}

#[test]
fn commitment_vector() {
    let v = find("pairing", "pair-commitment-top-bit");
    let key: [u8; 32] = arr(&v["inputs"]["joiner_static_public_key"]);
    assert_eq!(
        commitment(&key).to_vec(),
        unhex(&v["outputs"]["commitment"])
    );
    let mut cleared = key;
    cleared[31] &= 0x7f;
    assert_eq!(
        commitment(&cleared).to_vec(),
        unhex(&v["outputs"]["not_the_commitment"])
    );
}

#[test]
fn binding_vector() {
    let v = find("pairing", "pair-payload-own-device");
    let payload = PairPayload::decode(&cbor(&v)).unwrap();
    let h = arr(&v["inputs"]["h"]);
    let identity = verify::card(payload.card, NOW).unwrap().identity;
    let check = |role| verify_binding_raw(&identity, &h, role, &payload.binding);
    assert!(check(Role::Joiner));
    assert!(!check(Role::Inviter));
}

#[test]
fn pairs_by_invite_with_the_spec_lengths() {
    let (mut inviter, mut joiner, first) = parties();
    let (second, third) = handshake(&mut inviter, &mut joiner, &first);
    // Message 1: `e`, then the commitment under the key psk modes derive from `e`, with its tag. Message 2:
    // `e`, `s` and its tag, the empty payload's tag. Message 3: `s` and its tag, the empty payload's tag.
    let lengths = [&first, &second, &third].map(|m| bytes(m).len());
    assert_eq!(lengths, [32 + 32 + 16, 32 + 32 + 16 + 16, 32 + 16 + 16]);
    assert_eq!(lengths, [80, 96, 64]);
    assert_paired(&mut inviter, &mut joiner);
}

#[test]
fn pairs_by_code() {
    let code = PairCode::parse("042 123 456").unwrap();
    let (mut inviter, spake_b) = Inviter::with_code(&code, NOW, T).unwrap();
    let (mut joiner, spake_a) = Joiner::with_code(&code, NOW, T).unwrap();
    assert!(matches!(spake_a, PairMsg::Spake2(_)));
    assert_eq!(inviter.handle(&spake_a, NOW).unwrap(), None);
    let first = joiner.handle(&spake_b, NOW).unwrap().unwrap();
    handshake(&mut inviter, &mut joiner, &first);
    assert_paired(&mut inviter, &mut joiner);
}

#[test]
fn two_runs_of_one_invite_give_different_sessions() {
    let mut seen = Vec::new();
    for _ in 0..2 {
        let (mut inviter, mut joiner, first) = parties();
        handshake(&mut inviter, &mut joiner, &first);
        confirm(&mut inviter, &mut joiner);
        seen.push((inviter.handshake_hash().unwrap(), inviter.emojis().unwrap()));
    }
    assert_ne!(seen[0].0, seen[1].0);
    // Equal emojis would be a 2^-24 coincidence.
    assert_ne!(seen[0].1, seen[1].1);
}

#[test]
fn wrong_code_fails_once_and_for_all() {
    let code = PairCode::parse("042 123 456").unwrap();
    let typo = PairCode::parse("042 123 457").unwrap();
    let (mut inviter, spake_b) = Inviter::with_code(&code, NOW, T).unwrap();
    let (mut joiner, spake_a) = Joiner::with_code(&typo, NOW, T).unwrap();
    inviter.handle(&spake_a, NOW).unwrap();
    let first = joiner.handle(&spake_b, NOW).unwrap().unwrap();
    let second = inviter.handle(&first, NOW).unwrap().unwrap();
    let third = joiner.handle(&second, NOW).unwrap().unwrap();
    // The psk is mixed in at message 3: that is where a wrong code fails on the inviter (§9.3 rule 5).
    assert_eq!(inviter.handle(&third, NOW), Err(Error::Rejected));
    assert!(inviter.emojis().is_none() && inviter.handshake_hash().is_none());
    // The joiner has sent message 3 but has nothing confirmed: no `h`, no emojis, no binding.
    let identity = IdentityKey::from_seed(&[1; 32]);
    assert!(joiner.emojis().is_none() && joiner.bind(&identity).is_none());
    // One attempt: the inviter takes nothing more, not even the same message again.
    assert_eq!(inviter.handle(&third, NOW), Err(Error::Rejected));
    let msg = joiner.encrypt(b"pair-payload", NOW).unwrap();
    assert_eq!(inviter.decrypt(&msg, NOW), Err(Error::Rejected));
}

#[test]
fn binding_is_over_the_session_and_the_peer_role() {
    let (mut inviter, mut joiner, first) = parties();
    let (ki, kj) = (
        IdentityKey::from_seed(&[1; 32]),
        IdentityKey::from_seed(&[2; 32]),
    );
    handshake(&mut inviter, &mut joiner, &first);
    assert!(
        joiner.bind(&kj).is_none(),
        "joiner binds before confirmation"
    );
    let by_inviter = inviter.bind(&ki).unwrap();
    assert!(!joiner.verify_peer_binding(&ki.public(), &by_inviter));
    confirm(&mut inviter, &mut joiner);
    let by_joiner = joiner.bind(&kj).unwrap();
    assert!(joiner.verify_peer_binding(&ki.public(), &by_inviter));
    assert!(inviter.verify_peer_binding(&kj.public(), &by_joiner));
    // A binding sent back to its signer is refused: the role is the peer's, not a free argument.
    assert!(!inviter.verify_peer_binding(&ki.public(), &by_inviter));
    assert!(!joiner.verify_peer_binding(&kj.public(), &by_joiner));
    // Nor does a binding of another session verify.
    let (mut other, mut other_joiner, first) = parties();
    handshake(&mut other, &mut other_joiner, &first);
    assert!(!other.verify_peer_binding(&kj.public(), &by_joiner));
}

#[test]
fn a_used_invite_starts_no_session() {
    assert_eq!(
        Inviter::with_invite(&invite(), true, NOW, T).map(|_| ()),
        Err(Error::NameplateUsed)
    );
}

#[test]
fn debug_prints_no_secret() {
    let shown = format!("{:?}", invite());
    assert!(shown.contains("relay.example.org") && !shown.contains("9, 9"));
    assert!(!shown.contains("7, 7"));
    let code = format!("{:?}", PairCode::parse("042 123 456").unwrap());
    assert!(!code.chars().any(|c| c.is_ascii_digit()));
}

#[test]
fn steps_and_channel_time_out() {
    assert_eq!(Timeouts::default(), T);
    let (mut inviter, mut joiner, first) = parties();
    assert_eq!(inviter.deadline(), NOW + 60);
    assert_eq!(inviter.handle(&first, NOW + 61), Err(Error::Expired));

    let mut inviter = Inviter::with_invite(&invite(), false, NOW, T).unwrap();
    let second = inviter.handle(&first, NOW + 50).unwrap().unwrap();
    assert_eq!(inviter.deadline(), NOW + 110);
    let third = joiner.handle(&second, NOW + 55).unwrap().unwrap();
    inviter.handle(&third, NOW + 110).unwrap();
    // After the handshake only the channel's end is left: the user's confirmation waits for it (§9.7).
    assert_eq!(inviter.deadline(), NOW + 600);
    let msg = joiner.encrypt(b"pair-done", NOW + 590).unwrap();
    assert_eq!(inviter.decrypt(&msg, NOW + 601), Err(Error::Expired));
}

#[test]
fn transport_plaintext_limit() {
    let (mut inviter, mut joiner, first) = parties();
    handshake(&mut inviter, &mut joiner, &first);
    let full = joiner.encrypt(&vec![5; 65519], NOW).unwrap();
    assert_eq!(bytes(&full).len(), 65535);
    assert_eq!(inviter.decrypt(&full, NOW).unwrap().len(), 65519);
    assert_eq!(joiner.encrypt(&vec![5; 65520], NOW), Err(Error::TooLarge));
}

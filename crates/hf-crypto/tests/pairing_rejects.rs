//! Pairing (wire.md §9.3, §9.4) against peers that cheat: a swapped static key, a bad commitment, payloads
//! where they must be empty, another psk or nameplate, reflected or invalid SPAKE2 messages, replayed or
//! reordered transport messages, and messages out of turn. Every one ends the session.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod pairing_common;
mod support;

use hf_crypto::Error;
use hf_crypto::pairing::{Inviter, Joiner, commitment};
use hf_proto::pairing::{PairCode, PairMsg};
use pairing_common::{
    T, confirm, handshake, invite, noise_key, parties, raw, raw_initiator, read, write,
};
use support::items::NOW;

#[test]
fn joiner_cannot_swap_its_static_key_after_committing() {
    // The attacker commits to one key in message 1 and, having seen message 2, sends another in message 3
    // (§9.4 rule 4): the key it would grind to match the emojis of another session.
    let (committed, swapped) = (noise_key(), noise_key());
    let mut inviter = Inviter::with_invite(&invite(), false, NOW, T).unwrap();
    let mut attacker = raw_initiator(&invite().psk, &swapped);
    let first = write(&mut attacker, &commitment(&committed.public));
    let second = inviter.handle(&first, NOW).unwrap().unwrap();
    read(&mut attacker, &second).unwrap();
    let third = write(&mut attacker, &[]);
    assert_eq!(inviter.handle(&third, NOW), Err(Error::Rejected));
    assert!(inviter.emojis().is_none() && inviter.handshake_hash().is_none());

    // The same attacker committing to the key it really uses completes, so the commitment was the cause.
    let mut inviter = Inviter::with_invite(&invite(), false, NOW, T).unwrap();
    let mut honest = raw_initiator(&invite().psk, &swapped);
    let first = write(&mut honest, &commitment(&swapped.public));
    let second = inviter.handle(&first, NOW).unwrap().unwrap();
    read(&mut honest, &second).unwrap();
    assert_eq!(inviter.handle(&write(&mut honest, &[]), NOW), Ok(None));
    assert!(inviter.emojis().is_some());
}

#[test]
fn message_one_must_carry_a_32_byte_commitment() {
    let mut inviter = Inviter::with_invite(&invite(), false, NOW, T).unwrap();
    let mut attacker = raw(&invite().psk, &invite().channel(), true);
    let first = write(&mut attacker, &[1; 31]);
    assert_eq!(inviter.handle(&first, NOW), Err(Error::Rejected));
}

#[test]
fn message_two_must_be_empty() {
    let (_, mut joiner, first) = parties();
    let mut attacker = raw(&invite().psk, &invite().channel(), false);
    read(&mut attacker, &first).unwrap();
    let second = write(&mut attacker, &[0]);
    assert_eq!(joiner.handle(&second, NOW), Err(Error::Rejected));
    assert_eq!(joiner.encrypt(b"x", NOW), Err(Error::Rejected));
}

#[test]
fn message_three_must_be_empty() {
    let mut inviter = Inviter::with_invite(&invite(), false, NOW, T).unwrap();
    let key = noise_key();
    let mut attacker = raw_initiator(&invite().psk, &key);
    let second = inviter
        .handle(&write(&mut attacker, &commitment(&key.public)), NOW)
        .unwrap()
        .unwrap();
    read(&mut attacker, &second).unwrap();
    let third = write(&mut attacker, &[0]);
    assert_eq!(inviter.handle(&third, NOW), Err(Error::Rejected));
    assert!(inviter.handshake_hash().is_none());
}

#[test]
fn joiner_has_nothing_against_a_peer_with_another_psk() {
    // The peer answers message 1 and 2 (the psk is not mixed in yet) but cannot read message 3, so it
    // cannot send a transport message the joiner reads: the joiner never gets `h` or emojis.
    let (_, mut joiner, first) = parties();
    let mut attacker = raw(&[8; 32], &invite().channel(), false);
    read(&mut attacker, &first).unwrap();
    let second = write(&mut attacker, &[]);
    let third = joiner.handle(&second, NOW).unwrap().unwrap();
    assert!(read(&mut attacker, &third).is_err());
    assert!(joiner.handshake_hash().is_none() && joiner.emojis().is_none());
    assert!(joiner.encrypt(b"pair-payload", NOW).is_ok());
    let forged = PairMsg::Transport(vec![3; 40]);
    assert_eq!(joiner.decrypt(&forged, NOW), Err(Error::Rejected));
    assert!(joiner.handshake_hash().is_none() && joiner.emojis().is_none());
}

#[test]
fn another_nameplate_does_not_complete() {
    // Same psk, another channel: the prologue is in `h`, the associated data of message 1's payload, so
    // the inviter already refuses message 1; and the joiner refuses a message 2 from the other channel.
    let (_, mut joiner, first) = parties();
    let mut other = invite();
    other.nameplate = [8; 16];
    let mut inviter = Inviter::with_invite(&other, false, NOW, T).unwrap();
    assert_eq!(inviter.handle(&first, NOW), Err(Error::Rejected));
    let (mut other_joiner, other_first) = Joiner::with_invite(&other, NOW, T).unwrap();
    let mut inviter = Inviter::with_invite(&other, false, NOW, T).unwrap();
    let second = inviter.handle(&other_first, NOW).unwrap().unwrap();
    assert_eq!(joiner.handle(&second, NOW), Err(Error::Rejected));
    assert!(other_joiner.handle(&second, NOW).is_ok());
}

#[test]
fn spake2_reflected_to_its_sender_is_rejected() {
    let code = PairCode::parse("042 123 456").unwrap();
    let (mut inviter, spake_b) = Inviter::with_code(&code, NOW, T).unwrap();
    assert_eq!(inviter.handle(&spake_b, NOW), Err(Error::Rejected));
    let (mut joiner, spake_a) = Joiner::with_code(&code, NOW, T).unwrap();
    assert_eq!(joiner.handle(&spake_a, NOW), Err(Error::Rejected));
    assert_eq!(joiner.handle(&spake_a, NOW), Err(Error::Rejected));
}

#[test]
fn spake2_element_off_the_curve_is_rejected() {
    // Small `y` values: about half are not on the curve. Those are refused and end the session; the
    // others are taken (any valid element is, the password decides later).
    let code = PairCode::parse("042 123 456").unwrap();
    let (mut rejected, mut taken) = (0, 0);
    for y in 2..40u8 {
        let (mut inviter, _) = Inviter::with_code(&code, NOW, T).unwrap();
        let mut m = [0u8; 33];
        m[0] = b'A';
        m[1] = y;
        match inviter.handle(&PairMsg::Spake2(m), NOW) {
            Err(Error::Rejected) => {
                rejected += 1;
                assert_eq!(inviter.encrypt(b"x", NOW), Err(Error::Rejected));
            }
            Ok(None) => taken += 1,
            other => panic!("{other:?}"),
        }
    }
    assert!(rejected > 0 && taken > 0, "{rejected} {taken}");
}

#[test]
fn transport_replayed_or_reordered_ends_the_session() {
    let (mut inviter, mut joiner, first) = parties();
    handshake(&mut inviter, &mut joiner, &first);
    confirm(&mut inviter, &mut joiner);
    let one = inviter.encrypt(b"one", NOW).unwrap();
    assert_eq!(joiner.decrypt(&one, NOW).unwrap(), b"one");
    assert_eq!(joiner.decrypt(&one, NOW), Err(Error::Rejected));
    assert!(joiner.handshake_hash().is_none());

    let (mut inviter, mut joiner, first) = parties();
    handshake(&mut inviter, &mut joiner, &first);
    let (one, two) = (
        joiner.encrypt(b"one", NOW).unwrap(),
        joiner.encrypt(b"two", NOW).unwrap(),
    );
    assert_eq!(inviter.decrypt(&two, NOW), Err(Error::Rejected));
    assert_eq!(inviter.decrypt(&one, NOW), Err(Error::Rejected));
}

#[test]
fn messages_out_of_turn_end_the_session() {
    let code = PairCode::parse("042 123 456").unwrap();
    let (mut inviter, spake_b) = Inviter::with_code(&code, NOW, T).unwrap();
    let mut by_invite = Inviter::with_invite(&invite(), false, NOW, T).unwrap();
    assert_eq!(by_invite.handle(&spake_b, NOW), Err(Error::BadRequest));
    let transport = PairMsg::Transport(vec![0; 16]);
    assert_eq!(inviter.handle(&transport, NOW), Err(Error::BadRequest));
    assert_eq!(inviter.encrypt(b"x", NOW), Err(Error::Rejected));
    // After the handshake, a handshake message given to `decrypt` is fatal too.
    let (mut inviter, mut joiner, first) = parties();
    handshake(&mut inviter, &mut joiner, &first);
    assert_eq!(inviter.decrypt(&first, NOW), Err(Error::BadRequest));
    assert_eq!(inviter.encrypt(b"x", NOW), Err(Error::Rejected));
}

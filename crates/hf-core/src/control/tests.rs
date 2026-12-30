#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::state::{Device, PrekeyEntry, Relay};
use hf_proto::common::Ext;

/// A device with keys, a card and nothing paired.
fn device(name: &str) -> State {
    let hex32 = || hex::encode(hf_crypto::random::bytes::<32>().unwrap());
    let now = state::now();
    let mut state = State {
        name: name.into(),
        identity: hex32(),
        mailbox: hex32(),
        node: hex32(),
        prekeys: vec![PrekeyEntry {
            created: now,
            secret: {
                use age::secrecy::ExposeSecret;
                hf_crypto::envelope::PrekeySecret::generate()
                    .to_secret()
                    .expose_secret()
                    .to_owned()
            },
        }],
        relay: Some(Relay {
            url: "https://relay.example".into(),
            ..Relay::default()
        }),
        ..State::default()
    };
    crate::card::replace_card(&mut state, now).unwrap();
    state
}

/// Pairs `a` and `b`: each issues one token and gets the other's.
fn pair(a: &mut State, b: &mut State) {
    let (a_to_b, b_to_a) = (hex::encode([1u8; 16]), hex::encode([2u8; 16]));
    a.devices.push(paired(b, &b_to_a, &a_to_b));
    b.devices.push(paired(a, &a_to_b, &b_to_a));
}

/// The entry `state` keeps of `peer`, with the token `peer` gave and the one `state` issued.
fn paired(peer: &State, token: &str, issued: &str) -> Device {
    Device {
        identity: hex::encode(identity(peer)),
        name: peer.name.clone(),
        platform: 1,
        card: peer.card.clone().unwrap(),
        token: token.into(),
        issued: issued.into(),
        prekey: String::new(),
        ..Device::default()
    }
}

fn identity(state: &State) -> PublicKey {
    use hf_crypto::keys::Signer;
    state::identity_key(state).unwrap().public()
}

#[test]
fn a_sealed_answer_opens_only_for_a_paired_device() {
    let (mut a, mut b) = (device("a"), device("b"));
    pair(&mut a, &mut b);
    let now = state::now();
    let to_a = crate::peer::find(&b, "a", now).unwrap();
    let replies = [
        Reply::Ack {
            transfer: [1; 16],
            manifest_hash: [2; 32],
        },
        Reply::Retry {
            transfer: [1; 16],
            chunks: vec![2, 3],
            attempt: 1,
        },
        decline(1),
        unsupported(1),
    ];
    let card = a.card.clone().unwrap();
    let card = SignedCard::decode(&hex::decode(card).unwrap()).unwrap();
    for reply in replies.into_iter().chain([Reply::Card(Box::new(card))]) {
        let (envelope, head) = seal(&b, &to_a, &reply, now).unwrap();
        assert_ne!(envelope, [1; 16]);
        assert!(head.len() < 64 * 1024);
        assert_eq!(open(&a, &head, now).unwrap(), (identity(&b), reply));
        assert!(open(&b, &head, now).is_err(), "not for b");
        let mut stranger = a.clone();
        stranger.devices.clear();
        assert!(open(&stranger, &head, now).is_err(), "not paired");
    }
}

fn watch() -> Watch<'static> {
    Watch {
        peer: [9; 32],
        transfer: [1; 16],
        manifest_hash: Some([2; 32]),
        chunks: 4,
        wait: Duration::ZERO,
        asked: Asked::default(),
        open: Box::new(|_| None),
    }
}

fn ack(transfer: u8, hash: u8) -> Reply {
    Reply::Ack {
        transfer: [transfer; 16],
        manifest_hash: [hash; 32],
    }
}

fn retry(transfer: u8, chunks: &[u64]) -> Reply {
    Reply::Retry {
        transfer: [transfer; 16],
        chunks: chunks.to_vec(),
        attempt: 1,
    }
}

#[test]
fn only_the_receivers_answer_about_this_manifest_counts() {
    let mut watch = watch();
    for (from, reply) in [
        (8, ack(1, 2)),
        (8, retry(1, &[1])),
        (9, ack(3, 2)),
        (9, ack(1, 3)),
        (9, retry(3, &[1])),
        (9, retry(1, &[5])),
    ] {
        let verdict = watch.judge(&[from; 32], &reply).unwrap();
        assert_eq!(verdict, Verdict::Ignored, "{reply:?}");
    }
    assert_eq!(watch.read(b"junk").unwrap(), Verdict::Ignored);
    assert_eq!(
        watch.judge(&[9; 32], &ack(1, 2)).unwrap(),
        Verdict::Confirmed
    );
}

#[test]
fn a_fourth_retry_of_a_chunk_is_an_error() {
    let mut watch = watch();
    for _ in 0..3 {
        let verdict = watch.judge(&[9; 32], &retry(1, &[3, 2])).unwrap();
        assert_eq!(verdict, Verdict::Rewind(2));
    }
    assert!(watch.judge(&[9; 32], &retry(1, &[3])).is_err());
}

fn decline(transfer: u8) -> Reply {
    Reply::Decline {
        transfer: [transfer; 16],
        reason: 3,
    }
}

fn unsupported(transfer: u8) -> Reply {
    Reply::Unsupported {
        transfer: [transfer; 16],
        what: 2,
    }
}

#[test]
fn a_decline_from_the_receiver_is_a_verdict() {
    let verdict = watch().judge(&[9; 32], &decline(1)).unwrap();
    assert_eq!(verdict, Verdict::Declined(3));
}

#[test]
fn a_decline_from_another_device_is_ignored() {
    let verdict = watch().judge(&[8; 32], &decline(1)).unwrap();
    assert_eq!(verdict, Verdict::Ignored);
}

#[test]
fn a_decline_of_another_transfer_is_ignored() {
    let verdict = watch().judge(&[9; 32], &decline(3)).unwrap();
    assert_eq!(verdict, Verdict::Ignored);
}

#[test]
fn unsupported_is_a_verdict() {
    let mut watch = watch();
    let verdict = watch.judge(&[9; 32], &unsupported(1)).unwrap();
    assert_eq!(verdict, Verdict::Unsupported);
    for (from, transfer) in [(8, 1), (9, 3)] {
        let verdict = watch.judge(&[from; 32], &unsupported(transfer)).unwrap();
        assert_eq!(verdict, Verdict::Ignored);
    }
}

#[test]
fn what_only_own_devices_share_is_not_opened_from_a_person() {
    use hf_proto::control::ReceivePrefs;
    use hf_proto::identity::contact_view::RelationSync;
    let (mut a, mut b) = (device("a"), device("b"));
    pair(&mut a, &mut b);
    let now = state::now();
    let to_a = crate::peer::find(&b, "a", now).unwrap();
    let card = SignedCard::decode(&hex::decode(b.card.clone().unwrap()).unwrap()).unwrap();
    let relation = RelationSync {
        relation: [1; 16],
        relation_type: 2,
        card,
        token_to_peer: [2; 16],
        token_from_peer: [3; 16],
        grant: None,
        active: true,
        counter: 1,
        accepted: false,
        ext: Ext::default(),
    };
    let prefs = ReceivePrefs {
        open_links: true,
        issued: now,
        ..ReceivePrefs::default()
    };
    let key = state::identity_key(&b).unwrap();
    let sealed = |control: Vec<u8>| {
        assert!(Control::decode(&control).is_ok());
        let seal = Seal {
            key: &key,
            to: &to_a.prekey,
            tag_key: TagKey::Token(to_a.token),
            created: now,
            expires: now + VALID,
        };
        seal_control(&seal, control).unwrap().head
    };
    // An own device's relation is heard; nothing does `receive-prefs` yet.
    let (_, heard) = open(&a, &sealed(relation.encode()), now).unwrap();
    assert!(matches!(heard, Reply::RelationSync { .. }));
    let refused = |a: &State, control| {
        let refused = open(a, &sealed(control), now);
        assert!(matches!(refused, Err(Error::Proto(ProtoError::Rejected))));
    };
    refused(&a, prefs.encode());
    a.devices[0].kind = crate::state::PairKind::Person;
    refused(&a, relation.encode());
}

// The question a reopened head brought is heard after the chunk that followed it.
#[test]
fn what_a_reopened_head_asked_about_a_chunk_put_since_is_ignored_once() {
    let mut watch = watch();
    let reopened = Reply::Retry {
        transfer: [1; 16],
        chunks: vec![2],
        attempt: 3,
    };
    let hear = |watch: &mut Watch<'_>, reply| watch.judge(&[9; 32], reply).unwrap();
    // Not put yet: it says where to go on.
    assert_eq!(hear(&mut watch, &reopened), Verdict::Rewind(2));
    watch.asked.put(2);
    assert_eq!(hear(&mut watch, &reopened), Verdict::Ignored);
    assert_eq!(hear(&mut watch, &reopened), Verdict::Rewind(2));
    // A chunk that broke is sent again, put or not.
    watch.asked.put(2);
    assert_eq!(hear(&mut watch, &retry(1, &[2])), Verdict::Rewind(2));
    // The ignored one was not counted: three were, and a fourth is refused.
    assert!(watch.judge(&[9; 32], &retry(1, &[2])).is_err());
}

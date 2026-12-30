//! Property tests for the pairing messages: one built-value round trip per message.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::Ext;
use hf_proto::identity::card::SignedCard;
use hf_proto::pairing::{
    Grant, Invite, PairCode, PairDone, PairFragment, PairMsg, PairPayload, PairRelayFrame,
    PairTransport,
};
use hf_proto::push::WakeToken;
use proptest::prelude::*;
use std::sync::LazyLock;
use support::load;

static CARD: LazyLock<SignedCard> = LazyLock::new(|| {
    let v = load("signatures")
        .into_iter()
        .find(|v| v.name == "card")
        .unwrap();
    SignedCard::decode(&v.cbor()).unwrap()
});
static TOKEN: LazyLock<WakeToken> = LazyLock::new(|| {
    let v = load("wake-token")
        .into_iter()
        .find(|v| v.name == "wake-token-relation")
        .unwrap();
    WakeToken::decode(&v.cbor()).unwrap()
});

fn check<T: PartialEq + core::fmt::Debug>(
    v: &T,
    encode: impl Fn(&T) -> Vec<u8>,
    decode: impl Fn(&[u8]) -> Result<T, Error>,
) -> Result<(), TestCaseError> {
    let bytes = encode(v);
    let back = decode(&bytes);
    prop_assert_eq!(back.as_ref(), Ok(v));
    prop_assert_eq!(encode(&back.unwrap()), bytes);
    Ok(())
}

fn time() -> impl Strategy<Value = u64> {
    0..(1u64 << 40)
}

fn payload_strategy() -> impl Strategy<Value = PairPayload> {
    let fields = (
        any::<[u8; 64]>(),
        any::<[u8; 16]>(),
        any::<[u8; 16]>(),
        0..=4usize,
    );
    (fields, any::<bool>(), proptest::option::of("[a-zé ]{1,20}")).prop_map(
        |((binding, relation, send_token, n), person, label)| {
            let base = PairPayload {
                card: CARD.clone(),
                binding,
                relation,
                send_token,
                wake_tokens: (n > 0).then(|| vec![TOKEN.clone(); n]),
                ..PairPayload::default()
            };
            if person {
                let grant = label.map(|label| Grant {
                    folder: relation,
                    label,
                    ext: Ext::default(),
                });
                PairPayload {
                    relation_type: 2,
                    grant,
                    ..base
                }
            } else {
                PairPayload {
                    relation_type: 1,
                    ..base
                }
            }
        },
    )
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn invites(relay in "[a-z:/.]{1,80}", nameplate in any::<[u8; 16]>(), psk in any::<[u8; 32]>(), expires in time(), kind in 1..=3u64) {
        let i = Invite { relay, nameplate, psk, expires, kind, ext: Ext::default() };
        check(&i, Invite::encode, Invite::decode)?;
        prop_assert_eq!(Invite::from_link(&i.to_link()), Ok(i));
    }

    #[test]
    fn codes(digits in proptest::array::uniform9(0..=9u8)) {
        let code = PairCode::new(digits).unwrap();
        prop_assert_eq!(PairCode::parse(&code.to_string()), Ok(code));
    }

    #[test]
    fn relay_frames(tag in 1..=4u8, nameplate in "[0-9A-Za-z_-]{3,22}", expires in time(), bytes in proptest::collection::vec(any::<u8>(), 1..300), code in 1..=22u64) {
        let frame = match tag {
            1 => PairRelayFrame::Allocated { nameplate, expires, ext: Ext::default() },
            2 => PairRelayFrame::PeerJoined(Ext::default()),
            3 => PairRelayFrame::Peer(bytes),
            _ => PairRelayFrame::Closed { code: Error::from_code(code).unwrap(), ext: Ext::default() },
        };
        check(&frame, PairRelayFrame::encode, PairRelayFrame::decode)?;
    }

    #[test]
    fn participant_messages(tag in 1..=3u8, spake in any::<[u8; 33]>(), bytes in proptest::collection::vec(any::<u8>(), 1..300)) {
        let msg = match tag {
            1 => PairMsg::Spake2(spake),
            2 => PairMsg::Handshake(bytes),
            _ => PairMsg::Transport(bytes),
        };
        check(&msg, PairMsg::encode, PairMsg::decode)?;
    }

    #[test]
    fn fragments(last in any::<bool>(), bytes in proptest::collection::vec(any::<u8>(), 1..300)) {
        check(&PairFragment { last, bytes }, PairFragment::encode, PairFragment::decode)?;
    }

    #[test]
    fn payloads(p in payload_strategy()) {
        check(&p, PairPayload::encode, PairPayload::decode)?;
        check(&PairTransport::Payload(Box::new(p)), PairTransport::encode, PairTransport::decode)?;
    }

    #[test]
    fn dones(accepted in any::<bool>()) {
        let d = PairDone { accepted, ext: Ext::default() };
        check(&d, PairDone::encode, PairDone::decode)?;
        check(&PairTransport::Done(d), PairTransport::encode, PairTransport::decode)?;
    }
}

//! Pairing frames and items (wire.md §9.3 to §9.5): the relay's frames, the participants' messages, the
//! fragments of a `pair-transport` item, and the shape rules of `pair-payload`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::Ext;
use hf_proto::pairing::{
    Grant, PairDone, PairFragment, PairMsg, PairPayload, PairRelayFrame, PairTransport, Reassembly,
};
use hf_proto::push::WakeToken;
use support::load;

fn payload() -> PairPayload {
    let v = load("pairing")
        .into_iter()
        .find(|v| v.name == "pair-payload-own-device")
        .unwrap();
    PairPayload::decode(&v.cbor()).unwrap()
}

#[test]
fn relay_frames() {
    let frames = [
        (
            &[0x82, 0x02, 0xa0][..],
            PairRelayFrame::PeerJoined(Ext::default()),
        ),
        (
            &[0x82, 0x04, 0xa1, 0x01, 0x11],
            PairRelayFrame::Closed {
                code: Error::NameplateUsed,
                ext: Ext::default(),
            },
        ),
        (
            &[0x82, 0x04, 0xa1, 0x01, 0x17],
            PairRelayFrame::Closed {
                code: Error::Unknown(23),
                ext: Ext::default(),
            },
        ),
        (&[0x82, 0x03, 0x41, 0x07], PairRelayFrame::Peer(vec![7])),
        (
            &[
                0x82, 0x01, 0xa2, 0x01, 0x63, b'0', b'4', b'2', 0x02, 0x18, 0x64,
            ],
            PairRelayFrame::Allocated {
                nameplate: "042".into(),
                expires: 100,
                ext: Ext::default(),
            },
        ),
    ];
    for (bytes, frame) in frames {
        assert_eq!(PairRelayFrame::decode(bytes), Ok(frame.clone()));
        assert_eq!(frame.encode(), bytes);
    }
    let big = PairRelayFrame::Peer(vec![0; 65600]).encode();
    assert!(PairRelayFrame::decode(&big).is_ok());
    let bad = [
        PairRelayFrame::Peer(vec![0; 65601]).encode(),
        PairRelayFrame::Peer(Vec::new()).encode(),
        vec![0x82, 0x04, 0xa0], // closed without a code
        vec![0x82, 0x05, 0xa0], // unknown frame
        vec![0x82, 0x01, 0xa2, 0x01, 0x62, b'0', b'4', 0x02, 0x01], // 2-character nameplate
    ];
    for b in bad {
        assert_eq!(PairRelayFrame::decode(&b), Err(Error::BadRequest));
    }
}

#[test]
fn participant_messages() {
    let msgs = [
        PairMsg::Spake2([3; 33]),
        PairMsg::Handshake(vec![1; 48]),
        PairMsg::Transport(vec![2; 65535]),
    ];
    for m in msgs {
        assert_eq!(PairMsg::decode(&m.encode()), Ok(m));
    }
    let bad = [
        PairMsg::Transport(vec![2; 65536]).encode(),
        PairMsg::Handshake(Vec::new()).encode(),
        [&[0x82, 0x01, 0x58, 0x20][..], &[0; 32]].concat(), // 32-byte SPAKE2 message
        vec![0x82, 0x04, 0x41, 0x00],
    ];
    for b in bad {
        assert_eq!(PairMsg::decode(&b), Err(Error::BadRequest));
    }
}

#[test]
fn fragments_carry_one_item() {
    let mut item = payload().encode();
    item.resize(150_000, 0);
    let pieces = PairFragment::split(&item);
    assert_eq!(pieces.len(), 3);
    assert_eq!(pieces.iter().filter(|p| p.last).count(), 1);
    assert!(pieces[2].last);
    let mut joined = Reassembly::default();
    let mut out = None;
    for p in &pieces {
        let encoded = p.encode();
        assert!(encoded.len() <= 65519);
        out = joined
            .push(&PairFragment::decode(&encoded).unwrap())
            .unwrap();
    }
    assert_eq!(out, Some(item));
    let one = PairFragment::split(&[1]);
    assert_eq!(
        one,
        vec![PairFragment {
            last: true,
            bytes: vec![1]
        }]
    );
    assert_eq!(
        PairFragment::decode(&[0x82, 0xf5, 0x40]),
        Err(Error::BadRequest)
    );
    assert_eq!(
        PairFragment::decode(&[0x82, 0xf6, 0x41, 0x00]),
        Err(Error::BadRequest)
    );
}

#[test]
fn reassembly_stops_at_one_mib() {
    let mut joined = Reassembly::default();
    let piece = PairFragment {
        last: false,
        bytes: vec![0; 65000],
    };
    for _ in 0..16 {
        assert_eq!(joined.push(&piece), Ok(None));
    }
    assert_eq!(joined.push(&piece), Err(Error::BadRequest));
    let mut exact = Reassembly::default();
    let mut item = None;
    for p in PairFragment::split(&vec![0; 1024 * 1024]) {
        item = exact.push(&p).unwrap();
    }
    assert_eq!(item.map(|i| i.len()), Some(1024 * 1024));
}

#[test]
fn payload_shape_follows_relation_type() {
    let own = payload();
    let token = load("wake-token")
        .into_iter()
        .find(|v| v.name == "wake-token-self")
        .unwrap();
    let token = WakeToken::decode(&token.cbor()).unwrap();
    let with_tokens = PairPayload {
        wake_tokens: Some(vec![token.clone(); 4]),
        ..own.clone()
    };
    assert!(PairPayload::decode(&with_tokens.encode()).is_ok());
    let person = PairPayload {
        relation_type: 2,
        ..own.clone()
    };
    assert!(PairPayload::decode(&person.encode()).is_ok());
    let bad = [
        PairPayload {
            grant: Some(Grant::default()),
            ..own.clone()
        },
        PairPayload {
            relation_type: 3,
            ..own.clone()
        },
        PairPayload {
            wake_tokens: Some(vec![token; 5]),
            ..own.clone()
        },
        PairPayload {
            wake_tokens: Some(Vec::new()),
            ..own
        },
    ];
    for b in bad {
        assert_eq!(PairPayload::decode(&b.encode()), Err(Error::BadRequest));
    }
}

#[test]
fn transport_items_by_type() {
    let items = [PairTransport::Done(PairDone {
        accepted: true,
        ext: Ext::default(),
    })];
    for i in items {
        assert_eq!(PairTransport::decode(&i.encode()), Ok(i));
    }
    for bad in [
        &[0xa1, 0x01, 0x03][..],
        &[0xa1, 0x01, 0x04],
        &[0xa1, 0x01, 0x05],
        &[0xa0],
        &[0xa1, 0x01, 0x02],
        &[0xa2, 0x01, 0x02, 0x02, 0xf6],
    ] {
        assert_eq!(
            PairTransport::decode(bad),
            Err(Error::BadRequest),
            "{}",
            hex::encode(bad)
        );
    }
    // `crit` is part of `pair-payload` only: in `pair-done` key 0 is an ordinary unknown key.
    let done = PairDone::decode(&[0xa3, 0x00, 0x81, 0x09, 0x01, 0x02, 0x02, 0xf4]).unwrap();
    assert_eq!(done.ext.unknown().len(), 1);
}

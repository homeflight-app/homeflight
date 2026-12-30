//! Pairing (wire.md §9): the vectors of `pairing.json` round-trip byte for byte and the reject fails with
//! its error; the invite link, the code, the channel frames and fragments, and the handshake inputs.
//!
//! `pair-commitment-top-bit` is BLAKE3 of the joiner's static key (`hf-crypto`); only its input, the 32
//! bytes as received, is a byte layout. The binding signature itself is `hf-crypto`'s.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::Ext;
use hf_proto::pairing::{
    EMOJIS, Invite, PairCode, PairPayload, PairTransport, Role, base64url, binding_input,
    emoji_indexes, from_base64url, prologue,
};
use support::load;

#[test]
fn pairing_vectors() {
    for v in load("pairing") {
        match (v.cddl.as_deref(), v.accept()) {
            (Some("pair-payload"), true) => check_payload(&v),
            (Some("pair-relay-frame"), true) => {
                let bytes = v.cbor();
                let frame = hf_proto::pairing::PairRelayFrame::decode(&bytes).unwrap();
                assert_eq!(frame.encode(), bytes, "{}", v.name);
                assert_eq!(
                    frame,
                    hf_proto::pairing::PairRelayFrame::Closed {
                        code: Error::Unknown(v.output_u64("code")),
                        ext: Ext::default(),
                    },
                    "{}",
                    v.name
                );
            }
            (None, true) => {
                assert_eq!(v.name, "pair-commitment-top-bit");
                assert_eq!(v.input_hex("joiner_static_public_key").len(), 32);
            }
            _ => panic!("unhandled vector {}", v.name),
        }
    }
}

fn check_payload(v: &support::Vector) {
    let bytes = v.cbor();
    let payload = PairPayload::decode(&bytes).unwrap();
    assert_eq!(payload.encode(), bytes);
    assert_eq!(
        PairTransport::decode(&bytes).unwrap(),
        PairTransport::Payload(Box::new(payload.clone()))
    );
    let h = v.input_hex("h").try_into().unwrap();
    let role = match v.input_u64("role") {
        1 => Role::Inviter,
        _ => Role::Joiner,
    };
    assert_eq!(
        binding_input(&h, role),
        v.output_hex("binding_signed_message")
    );
    assert_eq!(payload.binding.to_vec(), v.output_hex("binding"));
}

#[test]
fn base64url_is_rfc4648_without_padding() {
    let cases = [
        ("", ""),
        ("f", "Zg"),
        ("fo", "Zm8"),
        ("foo", "Zm9v"),
        ("foob", "Zm9vYg"),
    ];
    for (plain, b64) in cases {
        assert_eq!(base64url(plain.as_bytes()), b64);
        assert_eq!(from_base64url(b64).unwrap(), plain.as_bytes());
    }
    assert_eq!(base64url(&[0xfb, 0xff]), "-_8");
    for bad in ["Zg==", "Z", "Zh", "Zm9", "Zm+v", "Zm/v", "Zm9v Yg"] {
        assert_eq!(from_base64url(bad), Err(Error::BadRequest), "{bad}");
    }
    assert!(from_base64url("Zm8").is_ok());
}

fn invite() -> Invite {
    Invite {
        relay: "https://relay.example.org".into(),
        nameplate: [0xfb; 16],
        psk: [7; 32],
        expires: 1_797_120_000,
        kind: 2,
        ext: Ext::default(),
    }
}

#[test]
fn invite_link_round_trips() {
    let link = invite().to_link();
    assert!(link.starts_with("https://homeflight.app/i#"));
    assert_eq!(Invite::from_link(&link).unwrap(), invite());
    assert_eq!(invite().channel().len(), 22);
    assert_eq!(&invite().channel()[..3], "-_v");
    let http = link.replace("https://", "http://");
    let kind_4 = Invite {
        kind: 4,
        ..invite()
    }
    .to_link();
    for bad in [
        http,
        kind_4,
        format!("{link}="),
        "https://homeflight.app/i#".into(),
    ] {
        assert_eq!(Invite::from_link(&bad), Err(Error::BadRequest), "{bad}");
    }
    let long = format!("https://homeflight.app/i#{}", "A".repeat(700));
    assert_eq!(Invite::from_link(&long), Err(Error::BadRequest));
}

#[test]
fn invite_needs_every_key() {
    let bytes = invite().encode();
    // `{1: ..., 2: ..., 3: ..., 4: ...}` without key 5: drop the last entry `05 02`.
    let mut no_kind = bytes[..bytes.len() - 2].to_vec();
    no_kind[0] -= 1;
    assert_eq!(Invite::decode(&no_kind), Err(Error::BadRequest));
    // `crit` naming key 6.
    let mut crit = vec![0xa6, 0x00, 0x81, 0x06];
    crit.extend_from_slice(&bytes[1..]);
    assert_eq!(Invite::decode(&crit), Err(Error::CriticalUnknown));
}

#[test]
fn codes() {
    let code = PairCode::parse("042 123 987").unwrap();
    assert_eq!(code.nameplate(), "042");
    assert_eq!(code.password(), "123987");
    assert_eq!(code.to_string(), "042 123 987");
    assert_eq!(PairCode::parse("042123987"), Ok(code));
    assert_eq!(PairCode::new([0, 4, 2, 1, 2, 3, 9, 8, 7]), Ok(code));
    for bad in [
        "042 123 98",
        "042 123 9870",
        "042-123-987",
        "04a 123 987",
        "",
    ] {
        assert_eq!(PairCode::parse(bad), Err(Error::BadRequest), "{bad}");
    }
    assert_eq!(
        PairCode::new([10, 0, 0, 0, 0, 0, 0, 0, 0]),
        Err(Error::BadRequest)
    );
}

#[test]
fn handshake_inputs() {
    assert_eq!(prologue("042"), b"homeflight/v1/pair\x00042");
    let h = [9; 32];
    let joiner = binding_input(&h, Role::Joiner);
    assert_eq!(joiner[..24], *b"homeflight/v1/pair-bind\x00");
    assert_eq!(joiner[24..56], h);
    assert_eq!(joiner[56..], [2]);
    assert_eq!(binding_input(&h, Role::Inviter)[56..], [1]);
    let mut e = [0xff; 32];
    assert_eq!(emoji_indexes(&e), [63; 4]);
    e[..3].copy_from_slice(&[0b0000_0100, 0b0010_0000, 0b1100_0100]);
    assert_eq!(emoji_indexes(&e), [1, 2, 3, 4]);
    assert_eq!((EMOJIS[0], EMOJIS[42], EMOJIS[63]), ("🐶", "❄️", "🔑"));
}

//! Control messages (wire.md §7): every control map of `spec/vectors/` decodes through `Control` and
//! re-encodes byte for byte, structural rejects fail with the expected error, and unknown kinds and types
//! are answered as §7.3 says.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::{Ext, Signed, Verified};
use hf_proto::control::{
    Ack, CardUpdate, ChunkRetry, Control, ErrorMsg, FolderEntry, Folders, Revoked, Unsupported,
    unknown_answer,
};
use hf_proto::envelope::manifest::{Manifest, SignedManifest};
use hf_proto::holder::ObjectZero;
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::contact_view::{RelationSync, TokenRotate};
use support::load;

/// Vectors whose outcome is decided by state (the prekey a sender used, held counters and token numbers,
/// who the paired device is), not by the bytes: they must decode, and the rest is decided elsewhere.
const STATE_ONLY: [&str; 3] = [
    "resend-request-old-prekey",
    "token-rotate-stale",
    "relation-sync-stale",
];

/// CDDL rules of the control maps that vectors carry.
const CONTROL_RULES: [&str; 9] = [
    "ack",
    "decline",
    "cancel",
    "error-msg",
    "wake-notice",
    "resend-request",
    "token-rotate",
    "relation-sync",
    "folders",
];

fn round_trip(bytes: &[u8]) -> Control {
    let c = Control::decode(bytes).unwrap();
    assert_eq!(c.encode(), bytes);
    c
}

#[test]
fn control_vectors() {
    for family in ["contacts", "resend", "common", "control"] {
        for v in load(family) {
            if !v
                .cddl
                .as_deref()
                .is_some_and(|r| CONTROL_RULES.contains(&r))
                && v.name != "invalid-utf8"
            {
                continue;
            }
            if STATE_ONLY.contains(&v.name.as_str()) {
                round_trip(&v.cbor());
                continue;
            }
            v.check(Control::decode(&v.cbor()), Control::encode);
        }
    }
}

#[test]
fn kind2_manifest_vectors() {
    for v in load("manifest")
        .iter()
        .filter(|v| v.name.starts_with("manifest-kind2"))
    {
        let signed = SignedManifest::decode(&v.cbor()).unwrap();
        let map = signed.unverified().control.as_deref().unwrap();
        let c = round_trip(map);
        assert_eq!(
            unknown_answer(
                &signed
                    .clone()
                    .verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true)
                    .unwrap()
            ),
            Ok(None)
        );
        for part in &v.parts {
            let bytes = hex::decode(&part.cbor).unwrap();
            match part.cddl.as_str() {
                "ack" => assert!(matches!(round_trip(&bytes), Control::Ack(_))),
                "wake-notice" => assert!(matches!(round_trip(&bytes), Control::WakeNotice(_))),
                "head" => {
                    let o = ObjectZero::decode(&bytes).unwrap();
                    assert!(matches!(o, ObjectZero::Head(_)));
                    assert_eq!(o.encode(), bytes);
                }
                "manifest" => {
                    assert_eq!(Manifest::decode(&bytes).unwrap().control, Some(c.encode()));
                }
                other => panic!("{}: unhandled part {other}", v.name),
            }
        }
    }
}

#[test]
fn ack_of_vector_names_kind1_manifest_hash() {
    let vectors = load("manifest");
    let kind1 = vectors.iter().find(|v| v.name == "manifest-kind1").unwrap();
    let ack = vectors
        .iter()
        .find(|v| v.name == "manifest-kind2-ack")
        .unwrap();
    let ack_map = ack.parts.iter().find(|p| p.cddl == "ack").unwrap();
    let Control::Ack(a) = Control::decode(&hex::decode(&ack_map.cbor).unwrap()).unwrap() else {
        panic!("not an ack");
    };
    assert_eq!(a.manifest_hash.to_vec(), kind1.output_hex("manifest_hash"));
    assert_eq!(a.transfer.to_vec(), kind1.input_hex("transfer_id"));
}

/// `{1: ty, 2: transfer}` plus `rest`, encoded by hand.
fn raw_map(ty: u64, rest: &[u8]) -> Vec<u8> {
    let mut out = vec![0xa2 + u8::from(!rest.is_empty()), 0x01];
    hf_proto::cbor::write_uint(&mut out, ty);
    out.extend_from_slice(&[0x02, 0x50]);
    out.extend_from_slice(&[7; 16]);
    out.extend_from_slice(rest);
    out
}

#[test]
fn list_types_decode_as_unknown() {
    for ty in [9, 17, 20, 22] {
        let map = raw_map(ty, &[]);
        assert_eq!(
            Control::decode(&map),
            Ok(Control::Unknown {
                ty,
                map: map.clone()
            }),
            "type {ty}"
        );
    }
    let card = SignedCard::decode(
        &load("signatures")
            .into_iter()
            .find(|v| v.name == "card")
            .unwrap()
            .cbor(),
    )
    .unwrap();
    let contacts = load("contacts");
    let cbor = |name: &str| contacts.iter().find(|v| v.name == name).unwrap().cbor();
    let messages = [
        Control::Ack(Ack {
            transfer: [1; 16],
            manifest_hash: [2; 32],
            received: 3,
            receipt: None,
            ext: Ext::default(),
        }),
        Control::ChunkRetry(ChunkRetry {
            transfer: [1; 16],
            chunks: vec![1],
            attempt: 1,
            ext: Ext::default(),
        }),
        Control::CardUpdate(Box::new(CardUpdate {
            card,
            ext: Ext::default(),
        })),
        Control::Revoked(Revoked {
            relation: [1; 16],
            at: 2,
            ext: Ext::default(),
        }),
        Control::RelationSync(Box::new(
            RelationSync::decode(&cbor("relation-sync")).unwrap(),
        )),
        Control::TokenRotate(TokenRotate::decode(&cbor("token-rotate")).unwrap()),
    ];
    for m in messages {
        let bytes = m.encode();
        assert_eq!(Control::decode(&bytes), Ok(m));
    }
}

#[test]
fn unknown_type_is_kept_and_answered() {
    let map = raw_map(25, &[0x03, 0x80]);
    let c = round_trip(&map);
    assert_eq!(
        c,
        Control::Unknown {
            ty: 25,
            map: map.clone()
        }
    );
    let m = Manifest {
        transfer_id: [9; 16],
        kind: 2,
        control: Some(map),
        ..Manifest::default()
    };
    let answer = unknown_answer(&verified(m.clone())).unwrap().unwrap();
    assert_eq!((answer.transfer, answer.kind_or_type), ([9; 16], 25));
    assert_eq!(
        Control::decode(&answer.encode()),
        Ok(Control::Unsupported(answer))
    );
}

#[test]
fn unknown_kind_is_answered_and_known_ones_are_not() {
    let m = Manifest {
        transfer_id: [3; 16],
        kind: 7,
        ..Manifest::default()
    };
    let answer = unknown_answer(&verified(m.clone())).unwrap().unwrap();
    assert_eq!((answer.transfer, answer.kind_or_type), ([3; 16], 7));
    assert_eq!(
        unknown_answer(&verified(Manifest {
            kind: 1,
            ..m.clone()
        })),
        Ok(None)
    );
    assert_eq!(
        unknown_answer(&verified(Manifest {
            kind: 2,
            ..m.clone()
        })),
        Err(Error::BadRequest)
    );
    let replies = [
        Unsupported {
            transfer: [1; 16],
            kind_or_type: 99,
            ext: Ext::default(),
        }
        .encode(),
        ErrorMsg {
            transfer: [1; 16],
            code: Error::Rejected,
            ext: Ext::default(),
        }
        .encode(),
    ];
    for map in replies {
        let m = Manifest {
            kind: 2,
            control: Some(map),
            ..m.clone()
        };
        assert_eq!(unknown_answer(&verified(m.clone())), Ok(None));
    }
}

#[test]
fn error_message_keeps_its_code() {
    for code in [0u8, 1, 22, 23] {
        let map = raw_map(16, &[0x03, code]);
        let Control::Error(e) = round_trip(&map) else {
            panic!("not an error")
        };
        let expected = Error::from_code(u64::from(code)).unwrap_or(Error::Unknown(u64::from(code)));
        assert_eq!(e.code, expected);
        assert_eq!(e.code.code(), u64::from(code));
    }
}

fn rejects(bytes: &[u8]) {
    assert_eq!(
        Control::decode(bytes),
        Err(Error::BadRequest),
        "{}",
        hex::encode(bytes)
    );
}

fn folder(id: u8, label: &str) -> FolderEntry {
    FolderEntry {
        folder_id: [id; 16],
        label: label.to_owned(),
        ext: Ext::default(),
    }
}

#[test]
fn folders_round_trip() {
    let m = Folders {
        folders: vec![folder(1, "Photos"), folder(2, "Documents")],
        issued: 7,
        ext: Ext::default(),
    };
    let bytes = m.encode();
    assert_eq!(Folders::decode(&bytes), Ok(m.clone()));
    assert_eq!(round_trip(&bytes), Control::Folders(m));
}

#[test]
fn folders_rejects_too_many() {
    let make = |n: u8| Folders {
        folders: (0..n).map(|i| folder(i, "f")).collect(),
        issued: 1,
        ext: Ext::default(),
    };
    assert!(Control::decode(&make(0).encode()).is_ok());
    assert!(Control::decode(&make(64).encode()).is_ok());
    rejects(&make(65).encode());
}

#[test]
fn folders_rejects_bad_label() {
    let make = |label: &str| Folders {
        folders: vec![folder(1, label)],
        issued: 1,
        ext: Ext::default(),
    };
    assert!(Control::decode(&make("a").encode()).is_ok());
    assert!(Control::decode(&make(&"a".repeat(64)).encode()).is_ok());
    rejects(&make("").encode());
    rejects(&make(&"a".repeat(65)).encode());
}

#[test]
fn folders_rejects_duplicate_id() {
    let m = Folders {
        folders: vec![folder(1, "Photos"), folder(1, "Backup")],
        issued: 1,
        ext: Ext::default(),
    };
    rejects(&m.encode());
}

fn verified(m: Manifest) -> Verified<Manifest> {
    Signed::new(m, [0; 64])
        .verify_with(&hf_proto::common::VerifyCap::for_hf_crypto(), |_| true)
        .unwrap()
}

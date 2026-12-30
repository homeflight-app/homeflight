//! Property tests for the control and holder messages: one built-value round trip per message, through its
//! own decoder and through `Control`, and mutated vectors that a decoder accepts re-encode to themselves.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::common::{Ext, Signed, check_item};
use hf_proto::control::{
    Ack, Cancel, CardUpdate, ChunkRetry, Control, Decline, ErrorMsg, FolderEntry, Folders,
    Guardians, PushRegistration, ResendRequest, Revoked, Unsupported, WakeNotice, WakeTokens,
};
use hf_proto::envelope::header::Head;
use hf_proto::holder::{HoldHead, HoldInstructions, ObjectZero, SignedHold};
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::prekey::SignedPrekey;
use proptest::prelude::*;
use std::sync::LazyLock;
use support::load;

fn vector(family: &str, name: &str) -> Vec<u8> {
    load(family)
        .into_iter()
        .find(|v| v.name == name)
        .unwrap()
        .cbor()
}

static CARD: LazyLock<SignedCard> =
    LazyLock::new(|| SignedCard::decode(&vector("signatures", "card")).unwrap());
static PREKEY: LazyLock<SignedPrekey> =
    LazyLock::new(|| SignedPrekey::decode(&vector("signatures", "prekey")).unwrap());
static TOKEN: LazyLock<Vec<u8>> = LazyLock::new(|| vector("wake-token", "wake-token-relation"));
static HEAD: LazyLock<Head> = LazyLock::new(|| {
    let v = load("manifest")
        .into_iter()
        .find(|v| v.name == "manifest-kind1")
        .unwrap();
    Head::decode(&v.output_hex("head")).unwrap()
});

static SEEDS: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let mut out = vec![
        CardUpdate {
            card: CARD.clone(),
            ext: Ext::default(),
        }
        .encode(),
        WakeTokens {
            tokens: vec![TOKEN.clone()],
            ext: Ext::default(),
        }
        .encode(),
        HoldHead {
            instructions: vec![1; 40],
            head: HEAD.clone(),
            ext: Ext::default(),
        }
        .encode(),
    ];
    for v in load("manifest")
        .iter()
        .filter(|v| v.name.starts_with("manifest-kind2"))
    {
        out.extend(v.parts.iter().map(|p| hex::decode(&p.cbor).unwrap()));
    }
    out.push(vector("resend", "resend-request"));
    out
});

/// `v` re-encodes, decodes to itself, and decodes through `Control` to the same bytes.
fn check<T: PartialEq + core::fmt::Debug>(
    v: &T,
    encode: impl Fn(&T) -> Vec<u8>,
    decode: impl Fn(&[u8]) -> Result<T, Error>,
) -> Result<(), TestCaseError> {
    let bytes = encode(v);
    prop_assert_eq!(&decode(&bytes)?, v);
    prop_assert_eq!(Control::decode(&bytes)?.encode(), bytes);
    Ok(())
}

fn id() -> impl Strategy<Value = [u8; 16]> {
    any::<[u8; 16]>()
}

fn time() -> impl Strategy<Value = u64> {
    0..1u64 << 40
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn acks(
        transfer in id(), manifest_hash in any::<[u8; 32]>(), received in time(),
        receipt in proptest::option::of(proptest::collection::vec(any::<u8>(), 0..400)),
    ) {
        check(&Ack { transfer, manifest_hash, received, receipt, ext: Ext::default() }, Ack::encode, Ack::decode)?;
    }

    #[test]
    fn declines_and_cancels(transfer in id(), d in 1..=5u64, c in 1..=4u64) {
        check(&Decline { transfer, reason: d, ext: Ext::default() }, Decline::encode, Decline::decode)?;
        check(&Cancel { transfer, reason: c, ext: Ext::default() }, Cancel::encode, Cancel::decode)?;
    }

    #[test]
    fn resend_requests(transfer in id(), resend in any::<u64>()) {
        let m = ResendRequest { transfer, prekey: PREKEY.clone(), resend, ext: Ext::default() };
        check(&m, ResendRequest::encode, ResendRequest::decode)?;
    }

    #[test]
    fn chunk_retries(transfer in id(), chunks in prop::collection::vec(1..=16384u64, 1..=64), attempt in 1..=3u64) {
        check(&ChunkRetry { transfer, chunks, attempt, ext: Ext::default() }, ChunkRetry::encode, ChunkRetry::decode)?;
    }

    #[test]
    fn unsupported_and_errors(transfer in id(), kind_or_type in any::<u64>(), code in 1..=22u64) {
        let u = Unsupported { transfer, kind_or_type, ext: Ext::default() };
        check(&u, Unsupported::encode, Unsupported::decode)?;
        let e = ErrorMsg { transfer, code: Error::from_code(code).unwrap(), ext: Ext::default() };
        check(&e, ErrorMsg::encode, ErrorMsg::decode)?;
    }

    #[test]
    fn card_updates(_n in 0..1u8) {
        check(&CardUpdate { card: CARD.clone(), ext: Ext::default() }, CardUpdate::encode, CardUpdate::decode)?;
    }

    #[test]
    fn wake_tokens(n in 1..=8usize) {
        let m = WakeTokens { tokens: vec![TOKEN.clone(); n], ext: Ext::default() };
        check(&m, WakeTokens::encode, WakeTokens::decode)?;
    }

    #[test]
    fn revocations(relation in id(), at in time()) {
        check(&Revoked { relation, at, ext: Ext::default() }, Revoked::encode, Revoked::decode)?;
    }

    #[test]
    fn wake_notices(
        transfer in id(), files in any::<u64>(), bytes in any::<u64>(), fetch in 1..=4u64,
        media_type in proptest::option::of("[a-z/]{1,64}"), sender in proptest::option::of(any::<[u8; 32]>()),
    ) {
        let m = WakeNotice { transfer, files, bytes, fetch, media_type, sender, ext: Ext::default() };
        check(&m, WakeNotice::encode, WakeNotice::decode)?;
    }

    #[test]
    fn push_registrations(
        service in 1..=2u64, token in "[0-9a-f]{1,512}", topic in "[a-z.]{1,255}", environment in 1..=2u64,
        mailbox in id(), relay in "[a-z:/.]{1,256}", issued in time(), valid in 0..=7 * 24 * 3600u64,
    ) {
        let m = PushRegistration {
            service, token, topic, environment, mailbox, relay, issued, valid_until: (issued + valid).min((1 << 40) - 1),
            ext: Ext::default(),
        };
        check(&m, PushRegistration::encode, PushRegistration::decode)?;
    }

    #[test]
    fn guardian_lists(n in 0..=8usize, issued in time()) {
        let m = Guardians { cards: vec![CARD.clone(); n], issued, ext: Ext::default() };
        check(&m, Guardians::encode, Guardians::decode)?;
    }

    #[test]
    fn folder_lists(n in 0..=64usize, issued in time()) {
        let folders = (0..n)
            .map(|i| FolderEntry {
                folder_id: [u8::try_from(i).unwrap(); 16],
                label: format!("folder {i}"),
                ext: Ext::default(),
            })
            .collect();
        let m = Folders { folders, issued, ext: Ext::default() };
        check(&m, Folders::encode, Folders::decode)?;
    }

    #[test]
    fn hold_heads(instructions in prop::collection::vec(any::<u8>(), 1..512)) {
        let h = HoldHead { instructions, head: HEAD.clone(), ext: Ext::default() };
        prop_assert_eq!(HoldHead::decode(&h.encode()), Ok(h.clone()));
        prop_assert_eq!(ObjectZero::decode(&h.encode()), Ok(ObjectZero::Hold(h)));
    }

    #[test]
    fn signed_holds(
        transfer_id in id(), sender in any::<[u8; 32]>(), send_token in id(), with_token in any::<bool>(),
        hold_until in time(), objects in 1..=16385u64, total_bytes in any::<u64>(), holder in id(),
        sig in any::<[u8; 64]>(),
    ) {
        let i = HoldInstructions {
            transfer_id, sender, target: CARD.clone(), send_token, wake_token: with_token.then(|| TOKEN.clone()),
            hold_until, objects, total_bytes, holder, ext: Ext::default(),
        };
        let s = Signed::new(i, sig);
        prop_assert_eq!(SignedHold::decode(&s.encode()), Ok(s));
    }
}

fn check_all(x: &[u8]) -> Result<(), TestCaseError> {
    let round_trips = [
        Control::decode(x).ok().map(|v| v.encode()),
        ObjectZero::decode(x).ok().map(|v| v.encode()),
        HoldInstructions::decode(x).ok().map(|v| v.encode()),
    ];
    for encoded in round_trips.into_iter().flatten() {
        prop_assert_eq!(&encoded[..], x);
        prop_assert!(check_item(x).is_ok());
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn mutated_vectors_round_trip_when_accepted(
        seed in any::<prop::sample::Index>(),
        edits in prop::collection::vec((any::<usize>(), any::<u8>(), any::<u8>()), 0..6),
    ) {
        let mut x = seed.get(&SEEDS).clone();
        for (at, byte, op) in edits {
            if x.is_empty() { x.push(byte); continue; }
            let i = at % x.len();
            match op % 4 {
                0 => x[i] ^= 1 << (byte % 8),
                1 => x[i] = byte,
                2 => x.insert(i, byte),
                _ => drop(x.remove(i)),
            }
        }
        check_all(&x)?;
    }
}

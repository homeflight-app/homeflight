//! Property tests for the push messages: one built-value round trip per message.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use hf_proto::Error;
use hf_proto::common::{Ext, Signed};
use hf_proto::limits::WAKE_TOKEN_MAX;
use hf_proto::push::{
    PushKey, PushKeys, PushOutcome, PushRequest, PushResult, SignedPushKeys, WakeBody, WakeScope,
    WakeToken,
};
use proptest::prelude::*;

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

fn token() -> impl Strategy<Value = WakeToken> {
    (
        any::<u64>(),
        time(),
        // §13 "Wake token": the encoded token is at most 2 KiB (WAKE_TOKEN_MAX): 25 bytes of map head, key id,
        // expiry and bstr head at their widest leave 2023 for `sealed`; the CDDL needs it non-empty.
        proptest::collection::vec(
            any::<u8>(),
            1..=usize::try_from(WAKE_TOKEN_MAX).unwrap() - 25,
        ),
    )
        .prop_map(|(key_id, expires, sealed)| WakeToken {
            key_id,
            expires,
            sealed,
            ext: Ext::default(),
        })
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn wake_tokens(t in token()) {
        check(&t, WakeToken::encode, WakeToken::decode)?;
    }

    #[test]
    fn wake_bodies(
        service in 1..=2u64, push_token in "[0-9a-f]{1,200}", topic in "[a-z.]{1,60}", environment in 1..=2u64,
        expires in time(), minted in time(), is_self in any::<bool>(), mailbox in any::<[u8; 16]>(), relation in any::<[u8; 16]>(),
    ) {
        let scope = if is_self { WakeScope::SelfToken } else { WakeScope::Relation { mailbox, relation } };
        let b = WakeBody { service, push_token, topic, environment, expires, minted, scope, ext: Ext::default() };
        check(&b, WakeBody::encode, WakeBody::decode)?;
    }

    #[test]
    fn push_keys(ids in proptest::collection::vec((any::<u64>(), "age1[a-z0-9]{10,60}", time()), 1..=2), issued in time(), sig in any::<[u8; 64]>()) {
        let keys = ids.into_iter().map(|(key_id, recipient, not_after)| PushKey { key_id, recipient, not_after, ext: Ext::default() }).collect();
        let s: SignedPushKeys = Signed::new(PushKeys { keys, issued, ext: Ext::default() }, sig);
        check(&s, SignedPushKeys::encode, SignedPushKeys::decode)?;
    }

    #[test]
    fn push_requests(t in token(), notice in proptest::option::of(proptest::collection::vec(any::<u8>(), 1..=2700)), mailbox in proptest::option::of(any::<[u8; 16]>())) {
        let r = PushRequest { token: t, notice, mailbox, ext: Ext::default() };
        check(&r, PushRequest::encode, PushRequest::decode)?;
    }

    #[test]
    fn push_results(code in 1..=6u64) {
        let r = PushResult { outcome: PushOutcome::from_code(code).unwrap(), ext: Ext::default() };
        check(&r, PushResult::encode, PushResult::decode)?;
    }
}

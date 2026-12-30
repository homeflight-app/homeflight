//! Property tests for the relay API: one built-value round trip per message, live frame and header format.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use hf_proto::Error;
use hf_proto::common::{Ext, Signed};
use hf_proto::push::{PushKey, PushKeys, WakeToken};
use hf_proto::relay::{
    Capabilities, Limits, LiveChallenge, LiveHello, LiveToClient, LiveToRelay, LiveWelcome,
    MailboxItem, MailboxList, OwnerAuth, PipeOffer, PowParams, PowSolution, QueryKind, QueryReply,
    QuotaStatus, QuotaStatusHeader, QuotaTier, Registration, RelayError, RelayQuery, Route,
    TokenUpdate, WakeRequest, WatchCreated, WatchRequest, format_hash_header, parse_hash_header,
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

fn client(m: &LiveToClient) -> Result<(), TestCaseError> {
    check(m, LiveToClient::encode, LiveToClient::decode)
}

fn relay(m: &LiveToRelay) -> Result<(), TestCaseError> {
    check(m, LiveToRelay::encode, LiveToRelay::decode)
}

fn time() -> impl Strategy<Value = u64> {
    0..(1u64 << 40)
}

fn tier() -> impl Strategy<Value = QuotaTier> {
    Just(QuotaTier::Free)
}

fn quota() -> impl Strategy<Value = QuotaStatus> {
    (tier(), any::<u64>(), any::<u64>(), time()).prop_map(|(tier, used, limit, resets)| {
        QuotaStatus {
            tier,
            used,
            limit,
            resets,
            ext: Ext::default(),
        }
    })
}

fn hashes(max: usize) -> impl Strategy<Value = Vec<[u8; 32]>> {
    proptest::collection::vec(any::<[u8; 32]>(), 0..=max)
}

fn pow() -> impl Strategy<Value = PowSolution> {
    (
        proptest::collection::vec(any::<u8>(), 16..=64),
        any::<[u8; 16]>(),
    )
        .prop_map(|(challenge, nonce)| PowSolution {
            challenge,
            nonce,
            ext: Ext::default(),
        })
}

fn registration() -> impl Strategy<Value = Registration> {
    pow().prop_map(Registration::Pow)
}

fn wake_token() -> impl Strategy<Value = WakeToken> {
    (
        any::<u64>(),
        time(),
        proptest::collection::vec(any::<u8>(), 1..900),
    )
        .prop_map(|(key_id, expires, sealed)| WakeToken {
            key_id,
            expires,
            sealed,
            ext: Ext::default(),
        })
}

fn notice() -> impl Strategy<Value = Option<Vec<u8>>> {
    proptest::option::of(proptest::collection::vec(any::<u8>(), 1..=2700))
}

fn id() -> impl Strategy<Value = [u8; 16]> {
    any::<[u8; 16]>()
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn relay_errors(code in 1..=22u64, retry_after in proptest::option::of(any::<u64>()), time in proptest::option::of(time())) {
        let e = RelayError { code: Error::from_code(code).unwrap(), retry_after, time, ext: Ext::default() };
        check(&e, RelayError::encode, RelayError::decode)?;
        client(&LiveToClient::Error(e))?;
    }

    #[test]
    fn quota_statuses(q in quota()) {
        check(&q, QuotaStatus::encode, QuotaStatus::decode)?;
        client(&LiveToClient::QuotaStatus(q))?;
    }

    #[test]
    fn pow_params(memory_kib in 8..=65536u64, iterations in 1..=3u64, bits in 0..=12u64) {
        let p = PowParams { memory_kib, iterations, bits, ext: Ext::default() };
        check(&p, PowParams::encode, PowParams::decode)?;
    }

    #[test]
    fn registrations(r in registration()) {
        check(&r, Registration::encode, Registration::decode)?;
    }

    #[test]
    fn challenges(nonce in any::<[u8; 32]>(), time in time(), registration in proptest::collection::vec(any::<u8>(), 16..=64)) {
        client(&LiveToClient::Challenge(LiveChallenge { nonce, time, registration, ext: Ext::default() }))?;
    }

    #[test]
    fn hellos(keys in any::<[[u8; 32]; 2]>(), sigs in any::<[[u8; 32]; 4]>(), registration in proptest::option::of(registration()), token_hashes in proptest::option::of(hashes(40))) {
        let sig = |a: [u8; 32], b: [u8; 32]| [a, b].concat().try_into().unwrap();
        let h = LiveHello {
            mailbox_key: keys[0], sig: sig(sigs[0], sigs[1]), node_id: keys[1], registration,
            token_hashes, node_sig: sig(sigs[2], sigs[3]), ext: Ext::default(),
        };
        relay(&LiveToRelay::Hello(Box::new(h)))?;
    }

    #[test]
    fn welcomes(quota in quota()) {
        client(&LiveToClient::Welcome(Box::new(LiveWelcome { quota, ext: Ext::default() })))?;
    }

    #[test]
    fn token_updates(add in hashes(1024), remove in hashes(8)) {
        let t = TokenUpdate { add, remove, ext: Ext::default() };
        check(&t, TokenUpdate::encode, TokenUpdate::decode)?;
        relay(&LiveToRelay::Tokens(t))?;
    }

    #[test]
    fn pipe_offers(transfer in id(), n in any::<u64>(), length in any::<u64>(), token_hash in any::<[u8; 32]>()) {
        client(&LiveToClient::PipeOffer(PipeOffer { transfer, n, length, token_hash, ext: Ext::default() }))?;
    }

    #[test]
    fn queries(id in any::<u64>(), card in any::<bool>(), token_hash in any::<[u8; 32]>(), device in id()) {
        let kind = if card { QueryKind::Card } else { QueryKind::WakeToken };
        client(&LiveToClient::Query(RelayQuery { id, kind, token_hash, device, ext: Ext::default() }))?;
    }

    #[test]
    fn query_replies(id in any::<u64>(), head in proptest::option::of(proptest::collection::vec(any::<u8>(), 1..=61440))) {
        relay(&LiveToRelay::QueryReply(QueryReply { id, head, ext: Ext::default() }))?;
    }

    #[test]
    fn capabilities(versions in proptest::collection::vec(any::<u64>(), 1..=8), mailbox in any::<bool>(), url in proptest::option::of("https://[a-z.]{1,100}"), limits in any::<[u64; 2]>(), stored in proptest::option::of(any::<u64>()), issued in time(), sig in any::<[u8; 64]>()) {
        let key = PushKey { key_id: 1, recipient: "age1abc".into(), not_after: issued, ext: Ext::default() };
        let push_keys = Signed::new(PushKeys { keys: vec![key], issued, ext: Ext::default() }, sig);
        let limits = Limits { pipe_wait: limits[0], free_quota: limits[1], mailbox_transfer_max: stored, ext: Ext::default() };
        let c = Capabilities { versions, mailbox, pow: PowParams::default(), push_keys, limits, iroh_relay: url, ext: Ext::default() };
        check(&c, Capabilities::encode, Capabilities::decode)?;
    }

    #[test]
    fn watches(expires in time(), token in proptest::option::of(wake_token()), notice in notice(), id in id()) {
        let w = WatchRequest { expires, token, notice, ext: Ext::default() };
        check(&w, WatchRequest::encode, WatchRequest::decode)?;
        let c = WatchCreated { id, expires, ext: Ext::default() };
        check(&c, WatchCreated::encode, WatchCreated::decode)?;
    }

    #[test]
    fn wakes(token in wake_token(), notice in notice()) {
        let w = WakeRequest { token, notice, ext: Ext::default() };
        check(&w, WakeRequest::encode, WakeRequest::decode)?;
    }

    #[test]
    fn mailbox_lists(items in proptest::collection::vec((id(), any::<u64>(), any::<u64>(), time()), 0..50)) {
        let items = items.into_iter().map(|(transfer, objects, bytes, deleted_at)| MailboxItem { transfer, objects, bytes, deleted_at, ext: Ext::default() }).collect();
        let l = MailboxList(items);
        check(&l, MailboxList::encode, MailboxList::decode)?;
    }

    #[test]
    fn owner_headers(key in any::<[u8; 32]>(), time in time(), halves in any::<[[u8; 32]; 2]>()) {
        let a = OwnerAuth { key, time, sig: [halves[0], halves[1]].concat().try_into().unwrap() };
        let [k, t, s] = a.headers();
        prop_assert_eq!(OwnerAuth::parse(&k.1, &t.1, &s.1), Ok(a));
    }

    #[test]
    fn hash_headers(h in any::<[u8; 32]>()) {
        prop_assert_eq!(parse_hash_header(&format_hash_header(&h)), Ok(h));
    }

    #[test]
    fn quota_status_headers(tier in tier(), left in any::<u64>(), resets in time()) {
        let h = QuotaStatusHeader { tier, left, resets };
        prop_assert_eq!(QuotaStatusHeader::parse(&h.format()), Ok(h));
    }

    #[test]
    fn routes(m in id(), t in id(), n in 0..=16384u64, code in 0..1000u16, invite in any::<[u8; 16]>()) {
        let routes = [
            Route::Capabilities, Route::Live, Route::Pipe(m, t, n), Route::Watch(m), Route::Wake(m),
            Route::WakeTokenQuery(m, t), Route::CardQuery(m, t), Route::MailboxTokens(m), Route::MailboxList(m),
            Route::MailboxTransfer(m, t), Route::MailboxObject(m, t, n), Route::Presence(m),
            Route::Pair(format!("{code:03}")), Route::Pair(hf_proto::pairing::base64url(&invite)), Route::PairCode,
        ];
        for r in routes {
            prop_assert_eq!(Route::parse(&r.target()), Ok(r));
        }
    }
}

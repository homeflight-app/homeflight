//! Relay API (wire.md §8): every vector of `relay-api.json` and the structure of `pow.json`. Accepts
//! round-trip byte for byte, headers as exact strings; structural rejects fail with their error.
//!
//! Vectors left to `hf-crypto` or the relay, which decode here: `live-hello-wrong-domain` (Ed25519),
//! `pow-too-few-bits` (Argon2id; only the bit count of the given output is checked) and
//! `pow-no-associated-data` (Argon2id).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_proto::Error;
use hf_proto::push::{PushRequest, PushResult};
use hf_proto::relay::{
    Capabilities, LiveToClient, LiveToRelay, MailboxList, OwnerAuth, PowParams, PowSolution,
    QuotaStatusHeader, QuotaTier, RelayError, Route, WakeRequest, WatchCreated, WatchRequest,
    format_hash_header, leading_zero_bits, live_hello_input, live_hello_tbs, node_proof_input,
    owner_request_input, owner_request_tbs, parse_hash_header, pow_password,
};
use support::{Vector, load};

const ORIGIN: &str = "https://relay.example.org";

fn owner_request(v: &Vector) -> OwnerAuth {
    let o = &v.outputs;
    let h = |k: &str| o[k].as_str().unwrap();
    let auth = OwnerAuth::parse(h("HF-Key"), h("HF-Time"), h("HF-Sig")).unwrap();
    for (name, value) in auth.headers() {
        assert_eq!(value, h(name), "{name}");
    }
    let i = &v.inputs;
    let path = i["path"].as_str().unwrap();
    let tbs = v.output_hex("owner_request_tbs");
    let body_hash = tbs[tbs.len() - 32..].try_into().unwrap();
    let built = owner_request_tbs(
        i["method"].as_str().unwrap(),
        path,
        i["origin"].as_str().unwrap(),
        v.input_u64("time"),
        &body_hash,
    );
    assert_eq!(built, tbs);
    assert!(owner_request_input(&tbs).starts_with(b"homeflight/v1/relay-request\0"));
    assert_eq!(Route::parse(path).unwrap().target(), path);
    auth
}

fn live_hello(v: &Vector) {
    let LiveToRelay::Hello(h) = LiveToRelay::decode(&v.cbor()).unwrap() else {
        panic!("{}: not a hello", v.name);
    };
    let nonce = v.input_hex("nonce").try_into().unwrap();
    let tbs = live_hello_tbs(&nonce, ORIGIN, &h.mailbox_key, &h.node_id);
    assert_eq!(tbs, v.output_hex("live_hello_tbs"));
    assert!(live_hello_input(&tbs).starts_with(b"homeflight/v1/live-hello\0"));
    assert!(node_proof_input(&tbs).starts_with(b"homeflight/v1/node-proof\0"));
}

fn live_welcome(v: &Vector) {
    let LiveToClient::Welcome(w) = LiveToClient::decode(&v.cbor()).unwrap() else {
        panic!("{}: not a welcome", v.name);
    };
    assert_eq!(w.quota.tier, QuotaTier::Free);
}

fn headers(v: &Vector, all: &[Vector]) {
    match v.name.as_str() {
        "owner-request-pipe-get" => _ = owner_request(v),
        "owner-request-clock" => {
            let first = all.iter().find(|x| x.name == "owner-request-pipe-get");
            let auth = owner_request(first.unwrap());
            assert_eq!(auth.check_time(auth.time + 60), Ok(()));
            assert_eq!(auth.check_time(v.input_u64("now")), Err(Error::AuthFailed));
        }
        "presence-header" => {
            let value = v.outputs["HF-Quota-Status"].as_str().unwrap();
            let h = QuotaStatusHeader::parse(value).unwrap();
            assert_eq!(h.tier, QuotaTier::Free);
            assert_eq!(
                (h.left, h.resets),
                (v.input_u64("left"), v.input_u64("resets"))
            );
            assert_eq!(h.format(), value);
        }
        other => panic!("{other}: no check"),
    }
}

fn check_body(v: &Vector) {
    let bytes = v.cbor();
    match v.cddl.as_deref().unwrap() {
        "capabilities" => v.check(Capabilities::decode(&bytes), Capabilities::encode),
        "live-to-client" => v.check(LiveToClient::decode(&bytes), LiveToClient::encode),
        "live-to-relay" => v.check(LiveToRelay::decode(&bytes), LiveToRelay::encode),
        "relay-error" => v.check(RelayError::decode(&bytes), RelayError::encode),
        "watch-request" => v.check(WatchRequest::decode(&bytes), WatchRequest::encode),
        "watch-created" => v.check(WatchCreated::decode(&bytes), WatchCreated::encode),
        "wake-request" => v.check(WakeRequest::decode(&bytes), WakeRequest::encode),
        "push-request" => v.check(PushRequest::decode(&bytes), PushRequest::encode),
        "push-result" => v.check(PushResult::decode(&bytes), PushResult::encode),
        "mailbox-list" => v.check(MailboxList::decode(&bytes), MailboxList::encode),
        "pow-params" => {
            // A client that cannot decode the parameters treats the relay as unavailable (§8.5 rule 3).
            assert_eq!(v.error(), "relay unavailable");
            assert_eq!(
                PowParams::decode(&bytes),
                Err(Error::BadRequest),
                "{}",
                v.name
            );
        }
        other => panic!("{}: unknown cddl {other}", v.name),
    }
}

#[test]
fn relay_api_vectors() {
    let all = load("relay-api");
    for v in &all {
        // `live-hello-wrong-domain` fails only its Ed25519 check: it must decode.
        if v.name == "live-hello-wrong-domain" {
            let m = LiveToRelay::decode(&v.cbor()).unwrap();
            assert_eq!(m.encode(), v.cbor());
            continue;
        }
        if v.cbor.is_none() {
            headers(v, &all);
            continue;
        }
        check_body(v);
        match v.name.as_str() {
            "live-hello" => live_hello(v),
            "live-welcome" => live_welcome(v),
            "wake-request" => {
                let token = v.inputs["HF-Token"].as_str().unwrap();
                assert_eq!(
                    format_hash_header(&parse_hash_header(token).unwrap()),
                    token
                );
            }
            _ => {}
        }
    }
}

#[test]
fn pow_vectors() {
    for v in load("pow") {
        match v.name.as_str() {
            "pow-default" => {
                let s = PowSolution::decode(&v.cbor()).unwrap();
                assert_eq!(s.encode(), v.cbor());
                assert_eq!(s.challenge, v.input_hex("challenge"));
                assert_eq!(s.nonce.to_vec(), v.output_hex("nonce"));
                let pk = v.input_hex("mailbox_pk").try_into().unwrap();
                let password = pow_password(&pk, &s.nonce);
                assert_eq!(password.to_vec(), [pk.as_slice(), &s.nonce].concat());
                let bits = leading_zero_bits(&v.output_hex("argon2id_output"));
                assert_eq!(u64::from(bits), v.output_u64("leading_zero_bits"));
                let p = PowParams::default();
                assert_eq!((p.memory_kib, p.iterations), (4096, 1));
                assert!(u64::from(bits) >= p.bits);
            }
            "pow-too-few-bits" => {
                let s = PowSolution::decode(&v.cbor()).unwrap();
                assert_eq!(s.encode(), v.cbor());
                let bits = leading_zero_bits(&v.input_hex("argon2id_output"));
                assert_eq!(u64::from(bits), v.input_u64("leading_zero_bits"));
                assert!(u64::from(bits) < PowParams::default().bits);
            }
            "pow-no-associated-data" => assert!(v.cbor.is_none()),
            other => panic!("{other}: no check"),
        }
    }
}

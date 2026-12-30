//! Signatures without a `signed<T>` wrapper (wire.md §2.3 rule 3): owner requests, the live hello and its
//! wrong-domain reject, the pairing binding, and the prekey of a `resend-request`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::{Error, ids, sign, verify};
use hf_proto::control::ResendRequest;
use hf_proto::pairing::{PairPayload, Role, binding_input};
use hf_proto::relay::{LiveToRelay, OwnerAuth, owner_request_tbs};
use support::items::{NOW, ORIGIN};
use support::{arr, cbor, find, unhex};

#[test]
fn owner_request() {
    let v = find("relay-api", "owner-request-pipe-get");
    let (i, o) = (&v["inputs"], &v["outputs"]);
    let auth = OwnerAuth::parse(
        o["HF-Key"].as_str().unwrap(),
        o["HF-Time"].as_str().unwrap(),
        o["HF-Sig"].as_str().unwrap(),
    )
    .unwrap();
    let body = hf_crypto::kdf::hash(i["body"].as_str().unwrap().as_bytes());
    let path = i["path"].as_str().unwrap();
    let time = i["time"].as_u64().unwrap();
    let tbs = owner_request_tbs("GET", path, ORIGIN, time, &body);
    assert_eq!(tbs, unhex(&o["owner_request_tbs"]));
    let mailbox = ids::mailbox_id(&auth.key);
    assert!(path.contains(&hex::encode(mailbox)));
    let check = |method: &str, path: &str, mailbox: &[u8; 16], now: u64| {
        verify::owner_request(&auth, method, path, ORIGIN, &body, mailbox, now)
    };
    assert_eq!(check("GET", path, &mailbox, time), Ok(()));
    assert_eq!(check("GET", path, &mailbox, time + 60), Ok(()));
    assert_eq!(check("PUT", path, &mailbox, time), Err(Error::AuthFailed));
    assert_eq!(
        check("GET", "/v1/other", &mailbox, time),
        Err(Error::AuthFailed)
    );
    assert_eq!(check("GET", path, &[0; 16], time), Err(Error::AuthFailed));
    assert_eq!(
        check("GET", path, &mailbox, time + 61),
        Err(Error::AuthFailed)
    );
}

fn hello(name: &str) -> hf_proto::relay::LiveHello {
    match LiveToRelay::decode(&cbor(&find("relay-api", name))).unwrap() {
        LiveToRelay::Hello(h) => *h,
        _ => panic!("{name}: not a hello"),
    }
}

#[test]
fn live_hello() {
    let nonce = arr(&find("relay-api", "live-hello")["inputs"]["nonce"]);
    assert_eq!(
        verify::live_hello(&hello("live-hello"), &nonce, ORIGIN),
        Ok(())
    );
    let wrong = hello("live-hello-wrong-domain");
    assert_eq!(
        verify::live_hello(&wrong, &nonce, ORIGIN),
        Err(Error::AuthFailed)
    );
    let h = hello("live-hello");
    assert_eq!(
        verify::live_hello(&h, &[0; 32], ORIGIN),
        Err(Error::AuthFailed)
    );
    let other = "https://other.example.org";
    assert_eq!(
        verify::live_hello(&h, &nonce, other),
        Err(Error::AuthFailed)
    );
}

#[test]
fn pairing_binding() {
    let v = find("pairing", "pair-payload-own-device");
    let payload = PairPayload::decode(&cbor(&v)).unwrap();
    let h = arr(&v["inputs"]["h"]);
    let input = binding_input(&h, Role::Joiner);
    assert_eq!(input, unhex(&v["outputs"]["binding_signed_message"]));
    assert_eq!(payload.binding.to_vec(), unhex(&v["outputs"]["binding"]));
    let card = verify::card(payload.card, NOW).unwrap();
    assert!(sign::verify_message(
        &card.identity,
        &input,
        &payload.binding
    ));
    let inviter = binding_input(&h, Role::Inviter);
    assert!(!sign::verify_message(
        &card.identity,
        &inviter,
        &payload.binding
    ));
}

#[test]
fn resend_request_prekey() {
    let v = find("resend", "resend-request");
    let r = ResendRequest::decode(&cbor(&v)).unwrap();
    let sig = &v["outputs"]["prekey_signature"];
    assert_eq!(r.prekey.sig().to_vec(), unhex(&sig["signature"]));
    let prekey = verify::prekey(r.prekey, NOW).unwrap();
    assert_eq!(
        prekey.created,
        v["inputs"]["new_prekey_created"].as_u64().unwrap()
    );
}

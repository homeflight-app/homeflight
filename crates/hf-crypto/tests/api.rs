//! The misuse-resistant API: each role key's typed signing methods reproduce the signatures of the
//! vectors (wrong-role signing does not compile: doctests of `keys`), only `hf-crypto` names the
//! capability that builds a `Verified`, and MACs compare in constant time only.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use std::path::Path;

use hf_crypto::kdf;
use hf_crypto::kdf::{MacKey, Tag};
use hf_crypto::keys::{IdentityKey, MailboxKey, NodeKey, PushSigningKey, Signer};
use hf_proto::common::{Signable, Signed};
use hf_proto::envelope::manifest::Manifest;
use hf_proto::identity::card::Card;
use hf_proto::identity::prekey::Prekey;
use hf_proto::pairing::{PairPayload, Role};
use hf_proto::push::PushKeys;
use hf_proto::relay::{LiveToRelay, OwnerAuth};
use support::items::ORIGIN;
use support::{arr, cbor, find};

fn seed(name: &str) -> [u8; 32] {
    arr(&find("signatures", name)["inputs"]["signer_seed"])
}

/// Signing the decoded value again with its role's key gives the vector's body and signature.
fn resigns<T: Signable + Clone>(name: &str, sign: impl Fn(T) -> Signed<T>) {
    let item = Signed::<T>::decode(&cbor(&find("signatures", name))).unwrap();
    let again = sign(item.unverified().clone());
    assert_eq!(again.body(), item.body(), "{name}");
    assert_eq!(again.sig(), item.sig(), "{name}");
}

#[test]
fn signed_types_sign_with_their_role() {
    let identity = |s| IdentityKey::from_seed(&seed(s));
    resigns::<Prekey>("prekey", |v| identity("prekey").sign(v));
    resigns::<Card>("card", |v| identity("card").sign(v));
    resigns::<Manifest>("manifest", |v| identity("manifest").sign(v));
    resigns::<PushKeys>("push-keys", |v| {
        PushSigningKey::from_seed(&seed("push-keys")).sign(v)
    });
}

#[test]
fn owner_request_and_live_hello_signers() {
    let mailbox = MailboxKey::from_seed(&seed("relay-request"));
    let v = find("relay-api", "owner-request-pipe-get");
    let (i, o) = (&v["inputs"], &v["outputs"]);
    let header = |k: &str| o[k].as_str().unwrap();
    let sent = OwnerAuth::parse(header("HF-Key"), header("HF-Time"), header("HF-Sig")).unwrap();
    let body = kdf::hash(i["body"].as_str().unwrap().as_bytes());
    let path = i["path"].as_str().unwrap();
    let time = i["time"].as_u64().unwrap();
    assert_eq!(
        mailbox.sign_owner_request("GET", path, ORIGIN, time, &body),
        sent
    );

    let v = find("relay-api", "live-hello");
    let LiveToRelay::Hello(hello) = LiveToRelay::decode(&cbor(&v)).unwrap() else {
        panic!("not a hello");
    };
    let nonce = arr(&v["inputs"]["nonce"]);
    let node = NodeKey::from_seed(&seed("node-proof-hello"));
    assert_eq!(hello.mailbox_key, mailbox.public());
    assert_eq!(
        mailbox.sign_live_hello(&nonce, ORIGIN, &hello.node_id),
        hello.sig
    );
    assert_eq!(
        node.sign_live_hello_proof(&nonce, ORIGIN, &hello.mailbox_key),
        hello.node_sig
    );
}

#[test]
fn pair_binding_signer() {
    let v = find("pairing", "pair-payload-own-device");
    let payload = PairPayload::decode(&cbor(&v)).unwrap();
    let identity = IdentityKey::from_seed(&seed("card"));
    assert_eq!(identity.public(), payload.card.unverified().identity);
    let h = arr(&v["inputs"]["h"]);
    assert_eq!(
        identity.sign_pair_binding(&h, Role::Joiner),
        payload.binding
    );
}

/// `.rs` and `.toml` files under `dir`, skipping build output (`target`) and hidden directories (`.git`).
fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy();
        if path.is_dir() {
            if name != "target" && !name.starts_with('.') {
                sources(&path, out);
            }
        } else if path.extension().is_some_and(|e| e == "rs" || e == "toml") {
            out.push(path);
        }
    }
}

/// The capability to make `Verified` items, raw signing and the MAC key bytes stay inside `hf-crypto`
/// (and `hf-proto`'s own tests for the capability). Scans the whole repository, so a new top-level
/// directory (mobile, tools) is covered without editing this list. Clippy's `disallowed-methods` would
/// not reach the `fuzz` and `tools/vectorgen` crates, which are outside the workspace.
#[test]
fn only_hf_crypto_builds_verified_items() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    sources(&root, &mut files);
    assert!(files.len() > 50);
    let rules: [(&str, &[&str]); 3] = [
        ("for_hf_crypto", &["crates/hf-crypto/", "crates/hf-proto/"]),
        ("sign_raw", &["crates/hf-crypto/"]),
        ("test-util", &["crates/hf-crypto/"]),
    ];
    let mut offenders = Vec::new();
    for f in &files {
        let rel = f
            .strip_prefix(&root)
            .unwrap()
            .to_string_lossy()
            .replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        // tokio has a feature of the same name, to stop the clock; its line, and only that, is not ours.
        let text: String = text
            .split_inclusive('\n')
            .filter(|l| *l != "tokio = { workspace = true, features = [\"test-util\"] }\n")
            .collect();
        for (name, allowed) in rules {
            if text.contains(name) && !allowed.iter().any(|a| rel.starts_with(a)) {
                offenders.push(format!("{rel}: {name}"));
            }
        }
    }
    assert!(offenders.is_empty(), "{offenders:?}");
}

#[test]
fn tags_compare_in_constant_time_and_keys_do_not_print() {
    let token = [5; 16];
    let tag = hf_crypto::tags::sender_tag(&token, &[1; 16]);
    assert!(tag == Tag::from_bytes(tag.to_bytes()));
    let mut other = tag.to_bytes();
    other[31] ^= 1;
    assert!(tag != Tag::from_bytes(other));
    let key = MacKey::derive(kdf::SENDER_TAG, &token);
    assert_eq!(format!("{key:?}"), "MacKey(..)");
}

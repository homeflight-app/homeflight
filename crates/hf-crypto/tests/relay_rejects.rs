//! Rejects of relay authentication: broken or swapped live hello signatures, and push key lists under
//! the wrong key or for the wrong age.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::keys::{MailboxKey, NodeKey, PushSigningKey, Signer};
use hf_crypto::{Error, verify};
use hf_proto::push::PushKeys;
use hf_proto::relay::LiveHello;
use support::items::{NOW, ORIGIN};

#[test]
fn live_hello_rejects() {
    let (mailbox, node) = (
        MailboxKey::generate().unwrap(),
        NodeKey::generate().unwrap(),
    );
    let nonce = [2; 32];
    let hello = LiveHello {
        mailbox_key: mailbox.public(),
        sig: mailbox.sign_live_hello(&nonce, ORIGIN, &node.public()),
        node_id: node.public(),
        node_sig: node.sign_live_hello_proof(&nonce, ORIGIN, &mailbox.public()),
        ..LiveHello::default()
    };
    assert_eq!(verify::live_hello(&hello, &nonce, ORIGIN), Ok(()));
    let mut bad_node = hello.clone();
    bad_node.node_sig[1] ^= 1;
    let mut bad_mailbox = hello.clone();
    bad_mailbox.sig[1] ^= 1;
    let mut swapped = hello.clone();
    (swapped.sig, swapped.node_sig) = (hello.node_sig, hello.sig);
    for h in [bad_node, bad_mailbox, swapped] {
        assert_eq!(
            verify::live_hello(&h, &nonce, ORIGIN),
            Err(Error::AuthFailed)
        );
    }
}

#[test]
fn push_keys_rejects() {
    let key = PushSigningKey::generate().unwrap();
    let signed = key.sign(PushKeys {
        issued: NOW,
        ..PushKeys::default()
    });
    let check = |k: &[u8; 32], newest| verify::push_keys(signed.clone(), k, newest).map(drop);
    assert_eq!(check(&key.public(), NOW), Ok(()));
    let wrong = PushSigningKey::generate().unwrap().public();
    assert_eq!(check(&wrong, 0), Err(Error::Rejected));
    assert_eq!(check(&key.public(), NOW + 1), Err(Error::Rejected));
}

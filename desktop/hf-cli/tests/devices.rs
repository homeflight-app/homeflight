//! Removing a paired device: it leaves the list, its envelopes are dropped, and an unknown name changes
//! nothing.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::receiver::{pair, state};
use common::{devices, dirs, home, ok_json, run, start, start_relay};
use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, NodeKey, Signer};
use hf_transport_relay::{RelayClient, RelayConfig, RelayKeys};

/// A 32-byte seed of hex in the state file.
fn seed(state: &serde_json::Value, key: &str) -> [u8; 32] {
    hex::decode(state[key].as_str().unwrap())
        .unwrap()
        .try_into()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_device_is_gone_from_the_list() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let removed = ok_json(&a, &["devices", "remove", "b"]).await;
    assert_eq!(removed["removed"], "b", "{removed}");
    assert!(devices(&a).await.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn envelope_of_a_removed_device_is_dropped() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    ok_json(&a, &["devices", "remove", "b"]).await;

    let dir = tmp.path().join("received");
    std::fs::create_dir_all(&dir).unwrap();
    let (receiver, first) = start(&a, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, b"test data").unwrap();
    let (ok, _out, err) = run(
        &b,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "a",
            "--retry-for",
            "5",
        ],
    )
    .await;
    assert!(!ok, "the removed device must not confirm the send: {err}");
    receiver.kill().await;
    let entries: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(std::result::Result::ok)
        .collect();
    assert!(
        entries.is_empty(),
        "the dropped envelope wrote files: {entries:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn removed_device_gets_404_from_the_relay() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    let c = home(tmp.path(), "c", &relay).await;
    pair(&a, &b).await;
    pair(&a, &c).await;

    let sa = state(&a);
    let issued = |name: &str| -> [u8; 16] {
        let device = sa["devices"]
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["name"] == name)
            .unwrap();
        hex::decode(device["issued"].as_str().unwrap())
            .unwrap()
            .try_into()
            .unwrap()
    };
    let (to_b, to_c) = (issued("b"), issued("c"));
    ok_json(&a, &["devices", "remove", "b"]).await;

    let sc = state(&c);
    let mut config = RelayConfig::new(relay.clone(), relay.clone());
    config.dev = true;
    let keys = RelayKeys {
        mailbox: MailboxKey::from_seed(&seed(&sc, "mailbox")),
        node: NodeKey::from_seed(&seed(&sc, "node")),
    };
    let (client, _events) = RelayClient::connect(config, keys).await.unwrap();
    let mailbox = mailbox_id(&MailboxKey::from_seed(&seed(&sa, "mailbox")).public());
    let dir = tmp.path().join("received");
    std::fs::create_dir_all(&dir).unwrap();
    let (receiver, first) = start(&a, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");
    // The receiver registers its tokens in the background, all in one first message.
    let live = async {
        while client.presence(&mailbox, &to_c).await.unwrap().is_none() {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let live = tokio::time::timeout(std::time::Duration::from_secs(20), live).await;
    assert!(live.is_ok(), "the paired device's token is not live");
    assert!(
        client.presence(&mailbox, &to_b).await.unwrap().is_none(),
        "the removed device still has a live token"
    );
    receiver.kill().await;
    client.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_of_an_unknown_name_fails() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;
    let before = std::fs::read(a.join("state.sealed")).unwrap();
    let (ok, _out, err) = run(&a, &["devices", "remove", "nadie"]).await;
    assert!(!ok, "an unknown name must fail: {err}");
    assert!(err.contains("no device `nadie`"), "{err}");
    assert_eq!(std::fs::read(a.join("state.sealed")).unwrap(), before);
}

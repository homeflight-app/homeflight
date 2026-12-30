//! `receive` keeps at most 8 transfers in progress: a ninth head is refused and the others go on.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::receiver::{client, pair, push, push_all_until, sealed, start_receiver};
use common::{dirs, home, start_relay};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
async fn ninth_active_head_is_refused_and_the_first_eight_go_on() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;
    let (transport, to) = client(&a, &b).await;

    let mut first = None;
    for i in 0..8 {
        let name = format!("eight-{i}.bin");
        let (tid, head, chunks) = sealed(&a, &name, b"test data");
        push(&transport, &to, tid, 0, &head).await;
        if i == 0 {
            first = Some((tid, chunks));
        }
    }
    let (ninth_tid, ninth_head, ninth_chunks) = sealed(&a, "ninth.bin", b"ninth");
    let (tid, chunks) = first.unwrap();
    let objects = [
        (ninth_tid, 0, &ninth_head[..]),
        (ninth_tid, ninth_chunks[0].0, &ninth_chunks[0].1[..]),
        (tid, chunks[0].0, &chunks[0].1[..]),
    ];
    let done = push_all_until(&transport, &to, &objects, receiver.next_json()).await;
    transport.close().await;
    assert_eq!(done["received"], json!(["eight-0.bin"]));
    let (ok, _) = receiver.finish().await;
    assert!(ok, "the receiver failed");
    assert_eq!(
        std::fs::read(dir.join("eight-0.bin")).unwrap(),
        b"test data"
    );
    assert!(!dir.join("ninth.bin").exists());
    let ninth = format!(".homeflight-partial/{}-0.partial", hex::encode(ninth_tid));
    assert!(!dir.join(ninth).exists());
}

//! `receive` drops a failed or stalled object read and goes on, and one stalled paired device does not
//! stop the other ways in.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use common::receiver::{client, pair, send_direct, start_receiver};
use common::{dirs, home, ok_json, start_relay};
use hf_proto::envelope::chunk::ObjectHeader;
use serde_json::json;
use tokio::io::AsyncWriteExt;

#[tokio::test(flavor = "multi_thread")]
async fn truncated_object_then_good_transfer_keeps_receiving() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    pair(&a, &b).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, false).await;

    // A peer that declares 1000 bytes, sends 10 and closes the connection.
    let (transport, to) = client(&a, &b).await;
    let transport = Arc::new(transport);
    let (mut writer, reader) = tokio::io::duplex(1024);
    writer.write_all(&[0u8; 10]).await.unwrap();
    let header = ObjectHeader {
        transfer_id: [8; 16],
        n: 0,
        length: 1000,
        ..ObjectHeader::default()
    };
    let sender = {
        let transport = Arc::clone(&transport);
        tokio::spawn(async move {
            let _ = transport.send_object(to, &header, reader).await;
        })
    };
    tokio::time::sleep(Duration::from_millis(500)).await;
    transport.close().await;
    sender.abort();
    drop(writer);

    let src = tmp.path().join("good.txt");
    std::fs::write(&src, b"good data").unwrap();
    send_direct(&a, &src).await;

    let done = receiver.next_json().await;
    assert_eq!(done["received"], json!(["good.txt"]));
    assert_eq!(std::fs::read(dir.join("good.txt")).unwrap(), b"good data");
    assert!(receiver.running(), "receive ended after a failed read");
}

#[tokio::test(flavor = "multi_thread")]
async fn stalled_paired_device_does_not_stop_the_relay_pipe() {
    let relay = start_relay().await;
    let tmp = dirs();
    let a = home(tmp.path(), "a", &relay).await;
    let b = home(tmp.path(), "b", &relay).await;
    let c = home(tmp.path(), "c", &relay).await;
    pair(&a, &b).await;
    pair(&b, &c).await;

    let dir = tmp.path().join("received");
    let mut receiver = start_receiver(&b, &dir, true).await;

    // The second paired device `c` declares 1000 bytes and stalls after 10, mid-object.
    let (bad, to) = client(&c, &b).await;
    let (mut writer, reader) = tokio::io::duplex(1024);
    writer.write_all(&[0u8; 10]).await.unwrap();
    let header = ObjectHeader {
        transfer_id: [9; 16],
        n: 0,
        length: 1000,
        ..ObjectHeader::default()
    };
    let stalled = tokio::spawn(async move {
        let _keep = writer;
        let _ = bad.send_object(to, &header, reader).await;
    });
    tokio::time::sleep(Duration::from_millis(500)).await;

    let src: PathBuf = tmp.path().join("pipe.bin");
    std::fs::write(&src, b"por el rele").unwrap();
    let sent = ok_json(
        &a,
        &["send", src.to_str().unwrap(), "--to", "b", "--via", "relay"],
    )
    .await;
    assert_eq!(sent["path"], "relay", "{sent}");

    let done = receiver.next_json().await;
    assert_eq!(done["received"], json!(["pipe.bin"]));
    let (ok, _) = receiver.finish().await;
    assert!(ok, "the receiver failed");
    stalled.abort();
    assert_eq!(std::fs::read(dir.join("pipe.bin")).unwrap(), b"por el rele");
}

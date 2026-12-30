//! The server mailbox client (§8.10).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::*;
use hf_crypto::kdf;
use hf_proto::Error;
use hf_proto::envelope::chunk::object_max;
use hf_proto::relay::{RelayError, Route, TokenUpdate};
use hf_transport_relay::{ClientError, MailboxClient, token_hash};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const SEND: [u8; 16] = [9; 16];

async fn enabled(edit: impl FnOnce(&mut hf_relay::config::Config)) -> Rig {
    rig(|c| {
        c.mailbox.enabled = true;
        edit(c);
    })
    .await
}

fn token_update() -> TokenUpdate {
    TokenUpdate {
        add: vec![token_hash(&SEND)],
        ..TokenUpdate::default()
    }
}

#[tokio::test]
async fn put_then_list_then_get_then_delete() {
    let r = enabled(|_| {}).await;
    let (live, _events) = client(&r, 1).await;
    let mb = MailboxClient::new(config(r.addr), keys(1)).unwrap();
    mb.tokens(&token_update()).await.unwrap();
    let mailbox = mailbox_id(1);
    let head = vec![1, 2, 3];
    mb.put(&mailbox, &T, 0, head.clone(), &SEND).await.unwrap();
    let list = mb.list().await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(
        (list[0].transfer, list[0].objects, list[0].bytes),
        (T, 1, 3)
    );
    assert!(list[0].deleted_at >= START);
    assert_eq!(mb.get(&T, 0).await.unwrap(), head);
    mb.delete(&T).await.unwrap();
    assert!(mb.list().await.unwrap().is_empty());
    assert_eq!(
        mb.get(&T, 0).await.unwrap_err().code(),
        Some(Error::NotFound)
    );
    live.close().await;
}

#[tokio::test]
async fn put_over_the_transfer_max_is_507() {
    let r = enabled(|c| c.mailbox.transfer_max = 10).await;
    let (live, _events) = client(&r, 1).await;
    let mb = MailboxClient::new(config(r.addr), keys(1)).unwrap();
    mb.tokens(&token_update()).await.unwrap();
    let mailbox = mailbox_id(1);
    mb.put(&mailbox, &T, 0, vec![1; 6], &SEND).await.unwrap();
    let err = mb
        .put(&mailbox, &T, 1, vec![2; 6], &SEND)
        .await
        .unwrap_err();
    assert_eq!(err.code(), Some(Error::QuotaExceeded));
    live.close().await;
}

#[tokio::test]
async fn a_relay_without_mailbox_answers_404_to_every_call() {
    let r = rig(|_| {}).await;
    let mb = MailboxClient::new(config(r.addr), keys(1)).unwrap();
    let mailbox = mailbox_id(1);
    let calls = [
        mb.tokens(&token_update()).await,
        mb.put(&mailbox, &T, 0, vec![1], &SEND).await,
        mb.list().await.map(|_| ()),
        mb.get(&T, 0).await.map(|_| ()),
        mb.delete(&T).await,
    ];
    for got in calls {
        assert_eq!(got.unwrap_err().code(), Some(Error::NotFound));
    }
}

#[tokio::test]
async fn list_needs_the_owner_signature() {
    let r = enabled(|_| {}).await;
    let (live, _events) = client(&r, 1).await;
    let target = Route::MailboxList(mailbox_id(1)).target();
    let auth = keys(2)
        .mailbox
        .sign_owner_request("GET", &target, ORIGIN, START, &kdf::hash(b""));
    let mut headers = String::new();
    for (name, value) in auth.headers() {
        let _ = std::fmt::Write::write_fmt(&mut headers, format_args!("{name}: {value}\r\n"));
    }
    let request =
        format!("GET {target} HTTP/1.1\r\nHost: relay.test\r\n{headers}Connection: close\r\n\r\n");
    let mut stream = tokio::net::TcpStream::connect(r.addr).await.unwrap();
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = Vec::new();
    stream.read_to_end(&mut raw).await.unwrap();
    let split = raw.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = std::str::from_utf8(&raw[..split]).unwrap();
    assert!(head.starts_with("HTTP/1.1 401"), "{head}");
    let err = RelayError::decode(&raw[split + 4..]).unwrap();
    assert_eq!(err.code, Error::AuthFailed);
    live.close().await;
}

#[tokio::test]
async fn a_get_answer_over_the_object_max_is_refused() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut s, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        while !head.windows(4).any(|w| w == b"\r\n\r\n") {
            let mut buf = [0u8; 512];
            let n = s.read(&mut buf).await.unwrap();
            head.extend_from_slice(&buf[..n]);
        }
        let len = object_max(0) + 1;
        let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: {len}\r\n\r\n");
        s.write_all(answer.as_bytes()).await.unwrap();
        tokio::time::sleep(Duration::from_secs(5)).await;
    });
    let mb = MailboxClient::new(config(addr), keys(1)).unwrap();
    let got = tokio::time::timeout(Duration::from_secs(2), mb.get(&T, 0))
        .await
        .expect("refused before reading the body");
    assert_eq!(got.unwrap_err(), ClientError::Protocol);
    server.abort();
}

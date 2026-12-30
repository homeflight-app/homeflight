//! The requests the system runs for the app, run here by plain HTTP against an in-process relay.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use hf_core::api::{Core, Direction, FileSource, HttpRequest};
use hf_delivery::SendState;
use reqwest::{Client, Method, Response};

use common::{Relay, delivered, paired_cores, until};

/// Two chunks.
const SIZE: usize = 17 * 1024 * 1024;

/// `a` sends a file of two chunks to `b`, which is not running.
async fn sent() -> (Core, Core, Relay, String, Vec<u8>) {
    let (a, b, relay) = paired_cores().await;
    let data: Vec<u8> = (0..=250).cycle().take(SIZE).collect();
    let path = relay.homes.path().join("big.bin");
    fs::write(&path, &data).unwrap();
    a.start().await;
    let files = vec![FileSource::Path(path)];
    let id = a.send_files("b", files).await.unwrap();
    (a, b, relay, id, data)
}

/// Runs `request` as the system would.
async fn run(request: &HttpRequest) -> Result<Response, reqwest::Error> {
    #[allow(deprecated)] // The ring provider the engine itself uses.
    let _ = rustls::crypto::ring::default_provider().install_default();
    let method = Method::from_bytes(request.method.as_bytes()).unwrap();
    let mut http = Client::new().request(method, &request.url);
    for (name, value) in &request.headers {
        http = http.header(name, value);
    }
    if let Some(file) = &request.body_file {
        http = http.body(fs::read(file).unwrap());
    }
    http.send().await
}

/// A `PUT` that waits until the receiver is there to take it.
async fn put(request: &HttpRequest) -> u16 {
    for _ in 0..100 {
        // Refused before its body is read, so the answer or a broken connection.
        match run(request).await.map(|r| r.status().as_u16()) {
            Ok(404) | Err(_) => {}
            Ok(status) => return status,
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    404
}

async fn parked(relay: &Relay, id: &str) {
    let head = relay
        .homes
        .path()
        .join(format!("b/inbox/.homeflight-partial/{id}.head"));
    for _ in 0..200 {
        if head.exists() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the head did not arrive");
}

fn inbox(relay: &Relay) -> PathBuf {
    relay.homes.path().join("b/inbox/big.bin")
}

/// Gets the head of the send `id` to `b` with `a`'s own request, and stops `b`.
async fn announce(a: &Core, b: &Core, relay: &Relay, id: &str) -> Vec<HttpRequest> {
    let puts = a.pipe_requests(id);
    b.start().await;
    assert_eq!(put(&puts[0]).await, 200);
    parked(relay, id).await;
    b.stop().await;
    a.pipe_done(id, 0, true, 200).await;
    a.pipe_requests(id)
}

/// Runs a `GET` while `put` feeds it, and returns what it got.
async fn fetch(get: &HttpRequest, put_request: &HttpRequest) -> Vec<u8> {
    let waiting = get.clone();
    let waiting = tokio::spawn(async move {
        let answer = run(&waiting).await.unwrap();
        assert_eq!(answer.status().as_u16(), 200);
        answer.bytes().await.unwrap().to_vec()
    });
    assert_eq!(put(put_request).await, 200);
    waiting.await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_described_puts_deliver_a_file_when_run_by_plain_http() {
    let (a, b, relay, id, data) = sent().await;
    let puts = a.pipe_requests(&id);
    assert_eq!(puts.iter().map(|r| r.n).collect::<Vec<_>>(), [0, 1, 2]);
    assert!(puts.iter().all(|r| r.method == "PUT"));
    b.start().await;
    for request in &puts {
        assert_eq!(put(request).await, 200);
        a.pipe_done(&id, request.n, true, 200).await;
        // Twice, as a system may say it.
        a.pipe_done(&id, request.n, true, 200).await;
        assert!(!request.body_file.as_ref().unwrap().exists());
    }
    assert!(a.pipe_requests(&id).is_empty());
    until(&a, &id, delivered).await;
    assert_eq!(fs::read(inbox(&relay)).unwrap(), data);
    // Late: the send is over.
    a.pipe_done(&id, 1, false, 0).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_described_chunks_may_arrive_in_any_order() {
    let (a, b, relay, id, data) = sent().await;
    let puts = a.pipe_requests(&id);
    b.start().await;
    for n in [0, 2, 1] {
        assert_eq!(put(&puts[n]).await, 200);
        a.pipe_done(&id, puts[n].n, true, 200).await;
        if n == 0 {
            parked(&relay, &id).await;
        }
    }
    until(&a, &id, delivered).await;
    assert_eq!(fs::read(inbox(&relay)).unwrap(), data);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pipe_done_with_a_failure_keeps_the_object_pending() {
    let (a, _b, _relay, id, _) = sent().await;
    let first = a.pipe_requests(&id);
    a.pipe_done(&id, 0, false, 0).await;
    a.pipe_done(&id, 1, true, 404).await;
    // Out of order: kept, and not asked for again.
    a.pipe_done(&id, 2, true, 200).await;
    let again = a.pipe_requests(&id);
    assert_eq!(again.iter().map(|r| r.n).collect::<Vec<_>>(), [0, 1]);
    assert_eq!(again[0].url, first[0].url);
    a.pipe_done(&id, 1, true, 200).await;
    a.pipe_done(&id, 0, true, 200).await;
    assert!(a.pipe_requests(&id).is_empty());
    let sends = a.transfers();
    let send = sends.iter().find(|t| t.id == id).unwrap();
    assert!(
        matches!(send.state, SendState::Waiting(_)),
        "{:?}",
        send.state
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn described_gets_complete_a_download() {
    let (a, b, relay, id, data) = sent().await;
    let puts = announce(&a, &b, &relay, &id).await;
    let gets = b.pipe_requests(&id);
    assert_eq!(gets.iter().map(|r| r.n).collect::<Vec<_>>(), [1, 2]);
    let mut bodies = Vec::new();
    for (get, put_request) in gets.iter().zip(&puts) {
        bodies.push(fetch(get, put_request).await);
    }
    // The second ends first and waits for its turn.
    for i in [1, 0] {
        fs::write(gets[i].download_to.as_ref().unwrap(), &bodies[i]).unwrap();
        b.pipe_done(&id, gets[i].n, true, 200).await;
    }
    assert_eq!(fs::read(inbox(&relay)).unwrap(), data);
    let listed = b.transfers();
    let got = listed.iter().find(|t| t.id == id).unwrap();
    assert_eq!(got.direction, Direction::Received);
    b.pipe_done(&id, 1, true, 200).await;
    assert!(b.pipe_requests(&id).is_empty());
}

/// The system writes where it is told, and the engine looks at what is there meanwhile.
#[tokio::test(flavor = "multi_thread")]
async fn a_chunk_half_downloaded_is_left_alone() {
    let (a, b, relay, id, data) = sent().await;
    let puts = announce(&a, &b, &relay, &id).await;
    let gets = b.pipe_requests(&id);
    let first = fetch(&gets[0], &puts[0]).await;
    let second = fetch(&gets[1], &puts[1]).await;
    let [to, next] = [0, 1].map(|i| gets[i].download_to.clone().unwrap());
    let half = &first[..first.len() / 2];
    fs::write(&to, half).unwrap();
    fs::write(&next, &second).unwrap();
    b.pipe_done(&id, 2, true, 200).await;
    assert_eq!(fs::read(&to).unwrap(), half);
    fs::write(&to, &first).unwrap();
    b.pipe_done(&id, 1, true, 200).await;
    assert_eq!(fs::read(inbox(&relay)).unwrap(), data);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tampered_downloaded_chunk_is_refused() {
    let (a, b, relay, id, _) = sent().await;
    let puts = announce(&a, &b, &relay, &id).await;
    let gets = b.pipe_requests(&id);
    let mut body = fetch(&gets[0], &puts[0]).await;
    body[100] ^= 1;
    let to = gets[0].download_to.as_ref().unwrap();
    fs::write(to, &body).unwrap();
    b.pipe_done(&id, 1, true, 200).await;
    assert!(!to.exists());
    assert!(!inbox(&relay).exists());
    let again = b.pipe_requests(&id);
    assert_eq!(again.iter().map(|r| r.n).collect::<Vec<_>>(), [1, 2]);
}

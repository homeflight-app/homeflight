//! A fake `hf-push`: records every `push-request` and answers the outcome the test sets.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::sync::{Arc, Mutex};

use hf_proto::push::{PushOutcome, PushRequest, PushResult, WakeToken};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

pub struct FakePush {
    pub url: String,
    pub seen: Arc<Mutex<Vec<PushRequest>>>,
    pub outcome: Arc<Mutex<PushOutcome>>,
}

impl FakePush {
    pub fn count(&self) -> usize {
        self.seen.lock().unwrap().len()
    }

    pub fn set(&self, outcome: PushOutcome) {
        *self.outcome.lock().unwrap() = outcome;
    }
}

pub async fn fake_push(first: PushOutcome) -> FakePush {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/push", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let outcome = Arc::new(Mutex::new(first));
    let (s, o) = (seen.clone(), outcome.clone());
    tokio::spawn(async move {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (s, o) = (s.clone(), o.clone());
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let body = loop {
                    let mut chunk = [0u8; 4096];
                    let n = stream.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") else {
                        continue;
                    };
                    let head = String::from_utf8_lossy(&buf[..end]).to_lowercase();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("content-length: "))
                        .unwrap()
                        .parse()
                        .unwrap();
                    if buf.len() >= end + 4 + len {
                        break buf[end + 4..end + 4 + len].to_vec();
                    }
                };
                s.lock().unwrap().push(PushRequest::decode(&body).unwrap());
                let result = PushResult {
                    outcome: *o.lock().unwrap(),
                    ..PushResult::default()
                }
                .encode();
                let head = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    result.len()
                );
                _ = stream.write_all(head.as_bytes()).await;
                _ = stream.write_all(&result).await;
            });
        }
    });
    FakePush { url, seen, outcome }
}

pub fn wake_token(tag: u8) -> WakeToken {
    WakeToken {
        key_id: 1,
        expires: super::common::START + 1000,
        sealed: vec![tag; 40],
        ..WakeToken::default()
    }
}

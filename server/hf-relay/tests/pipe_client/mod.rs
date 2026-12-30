//! A raw HTTP/1.1 client and fixtures for the pipe, quota and presence tests.
#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::format_push_string
)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;

use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::{ids, kdf};
use hf_proto::common::Id16;
use hf_proto::relay::{Registration, format_hash_header, hex};
use hf_relay::config::Config;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};

use crate::common::{Device, ORIGIN, Server, config, start};

/// The bytes of a request body.
pub enum Source {
    Bytes(Vec<u8>),
    /// `n` bytes of a repeating pattern, produced in pieces; the checksum is the wrapping sum.
    Pattern(u64),
}

pub fn pattern(len: usize, offset: u64) -> Vec<u8> {
    (0..len as u64)
        .map(|i| ((i + offset).wrapping_mul(31) % 251) as u8)
        .collect()
}

pub struct Resp {
    pub status: u16,
    pub headers: HashMap<String, String>,
    reader: BufReader<OwnedReadHalf>,
    _writer: tokio::task::JoinHandle<OwnedWriteHalf>,
}

impl Resp {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(String::as_str)
    }

    pub async fn body(mut self) -> Vec<u8> {
        let len: usize = self
            .header("content-length")
            .map_or(0, |l| l.parse().unwrap());
        let mut out = vec![0; len];
        if self.status != 0 {
            self.reader.read_exact(&mut out).await.unwrap_or_default();
        }
        out
    }

    /// Reads the whole body without keeping it: its length and wrapping byte sum.
    pub async fn drain(mut self) -> (u64, u64) {
        let (mut count, mut sum) = (0u64, 0u64);
        let mut buf = vec![0; 64 * 1024];
        loop {
            match self.reader.read(&mut buf).await {
                Ok(0) | Err(_) => return (count, sum),
                Ok(n) => {
                    count += n as u64;
                    sum = buf[..n]
                        .iter()
                        .fold(sum, |s, b| s.wrapping_add(u64::from(*b)));
                }
            }
        }
    }
}

pub async fn send(
    addr: SocketAddr,
    method: &str,
    target: &str,
    headers: &[(String, String)],
    body: Source,
) -> Resp {
    let stream = TcpStream::connect(addr).await.unwrap();
    let (rd, mut wr) = stream.into_split();
    let len = match &body {
        Source::Bytes(b) => b.len() as u64,
        Source::Pattern(n) => *n,
    };
    let mut head =
        format!("{method} {target} HTTP/1.1\r\nHost: relay.test\r\nConnection: close\r\n");
    for (k, v) in headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    if method == "PUT" || method == "POST" {
        head.push_str(&format!("Content-Length: {len}\r\n"));
    }
    head.push_str("\r\n");
    wr.write_all(head.as_bytes()).await.unwrap();
    let writer = tokio::spawn(async move {
        match body {
            Source::Bytes(b) => _ = wr.write_all(&b).await,
            Source::Pattern(n) => {
                let mut offset = 0;
                while offset < n {
                    let piece = pattern((n - offset).min(64 * 1024) as usize, offset);
                    if wr.write_all(&piece).await.is_err() {
                        break;
                    }
                    offset += piece.len() as u64;
                }
            }
        }
        wr
    });
    let mut reader = BufReader::new(rd);
    let mut line = String::new();
    reader.read_line(&mut line).await.unwrap();
    let status = line.split(' ').nth(1).map_or(0, |s| s.parse().unwrap_or(0));
    let mut headers = HashMap::new();
    loop {
        line.clear();
        if reader.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
            break;
        }
        if let Some((k, v)) = line.trim_end().split_once(": ") {
            headers.insert(k.to_lowercase(), v.to_owned());
        }
    }
    Resp {
        status,
        headers,
        reader,
        _writer: writer,
    }
}

pub struct Rig {
    pub server: Server,
    pub config: Config,
}

pub async fn rig(edit: impl FnOnce(&mut Config)) -> Rig {
    let mut c = config();
    c.limits.pipe_wait_secs = 1;
    c.limits.ip_per_second = 10_000;
    c.limits.mailbox_per_second = 10_000;
    edit(&mut c);
    Rig {
        server: start(c.clone()).await,
        config: c,
    }
}

pub fn token(b: u8) -> [u8; 32] {
    [b; 32]
}

pub fn token_header(b: u8) -> (String, String) {
    ("HF-Token".into(), format_hash_header(&token(b)))
}

pub fn mailbox_hex(key: &MailboxKey) -> String {
    hex(&ids::mailbox_id(&key.public()))
}

/// A device that registered and stays connected, accepting the sender token `token(1)` when asked.
pub async fn connected(rig: &Rig, seed: u8, tokens: &[u8]) -> Device {
    let mut d = Device::connect(&rig.server, MailboxKey::from_seed(&[seed; 32])).await;
    let solution = d.solve(&rig.config);
    let mut hello = d.hello(Some(Registration::Pow(solution)));
    hello.token_hashes = Some(tokens.iter().map(|t| ids::token_hash(&token(*t))).collect());
    d.send_hello(hello).await;
    assert!(d.recv().await.is_some(), "welcome");
    d
}

/// A registered mailbox that has no live connection.
pub async fn offline(rig: &Rig, seed: u8) -> MailboxKey {
    let d = connected(rig, seed, &[]).await;
    drop(d);
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    MailboxKey::from_seed(&[seed; 32])
}

pub fn now(rig: &Rig) -> u64 {
    rig.server.time.load(Ordering::Relaxed)
}

/// Owner request headers for a `method` request to `target`, plus `extra`.
pub fn owner(
    rig: &Rig,
    key: &MailboxKey,
    method: &str,
    target: &str,
    extra: &[(String, String)],
) -> Vec<(String, String)> {
    let auth = key.sign_owner_request(method, target, ORIGIN, now(rig), &kdf::hash(b""));
    let mut h: Vec<(String, String)> = auth
        .headers()
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
    h.extend(extra.iter().cloned());
    h
}

pub fn target(mailbox: &MailboxKey, transfer: &Id16, n: u64) -> String {
    format!("/v1/pipe/{}/{}/{n}", mailbox_hex(mailbox), hex(transfer))
}

pub fn put_headers(t: u8, extra: &[(String, String)]) -> Vec<(String, String)> {
    let mut h = vec![token_header(t)];
    h.extend(extra.iter().cloned());
    h
}

pub const T: Id16 = [7; 16];

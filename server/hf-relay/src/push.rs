//! The call to `hf-push` (§11.3): `POST /push` with a `push-request`, over plain HTTP on the internal network.
//! A minimal HTTP/1.1 client: one request, `Connection: close`, an answer of at most 4 KiB. Each request carries
//! `HF-Push-Auth: {unix time} {hex MAC}` keyed with the deployment's shared secret (§11.3 rule 5).

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hf_proto::Error;
use hf_proto::push::{PushOutcome, PushRequest, PushResult};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::config::Config;

const ANSWER_MAX: u64 = 4096;
/// How long the relay waits for `hf-push`; `hf-push` answers within a shorter deadline (§11.3 rule 6).
pub const WAIT: Duration = Duration::from_secs(5);
const MAC_DOMAIN: &[u8] = b"homeflight/v1/push-auth\n";

/// The secret shared with `hf-push`; its `Debug` shows nothing.
#[derive(Clone)]
pub struct Secret([u8; 32]);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

impl Secret {
    /// 64 hex digits, surrounding white space ignored.
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Secret> {
        let key = blake3::Hash::from_hex(text.trim()).ok()?;
        Some(Secret(*key.as_bytes()))
    }
}

/// The MAC of one request: keyed BLAKE3 over the method, path, time and body (§11.3 rule 5).
#[must_use]
pub fn mac(secret: &Secret, method: &str, path: &str, time: u64, body: &[u8]) -> blake3::Hash {
    let mut h = blake3::Hasher::new_keyed(&secret.0);
    h.update(MAC_DOMAIN);
    for part in [
        method.as_bytes(),
        path.as_bytes(),
        time.to_string().as_bytes(),
    ] {
        h.update(part);
        h.update(b"\n");
    }
    h.update(body);
    h.finalize()
}

/// `(host:port, path)` of an `http://host:port/path` URL.
#[must_use]
pub fn split_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("http://")?;
    let (authority, path) = rest.split_once('/').map_or((rest, ""), |(a, p)| (a, p));
    let ok = authority.contains(':') && !authority.contains(['/', ' ', '\r', '\n']);
    let clean = path.bytes().all(|b| b.is_ascii_graphic());
    (ok && clean && !authority.is_empty()).then_some((authority, path))
}

/// Sends `request` to `config.push_url`, signed with `config.push_secret`, and returns the outcome `hf-push`
/// reports.
///
/// # Errors
/// `PushFailed` when the URL is missing, the call fails or times out, or the answer is not a `push-result`.
pub async fn push(config: &Config, request: &PushRequest) -> Result<PushOutcome, Error> {
    let (authority, path) = config
        .push_url
        .as_deref()
        .and_then(split_url)
        .ok_or(Error::PushFailed)?;
    let body = request.encode();
    let path = format!("/{path}");
    let auth = config.push_secret.as_ref().map(|secret| {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let tag = mac(secret, "POST", &path, time, &body);
        format!("HF-Push-Auth: {time} {}\r\n", tag.to_hex())
    });
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: {authority}\r\nContent-Type: application/cbor\r\n{}\
         Content-Length: {}\r\nConnection: close\r\n\r\n",
        auth.unwrap_or_default(),
        body.len()
    );
    timeout(WAIT, exchange(authority, &head, &body))
        .await
        .map_err(|_| Error::PushFailed)?
}

async fn exchange(authority: &str, head: &str, body: &[u8]) -> Result<PushOutcome, Error> {
    let fail = |_| Error::PushFailed;
    let mut stream = TcpStream::connect(authority).await.map_err(fail)?;
    stream.write_all(head.as_bytes()).await.map_err(fail)?;
    stream.write_all(body).await.map_err(fail)?;
    let mut answer = Vec::new();
    stream
        .take(ANSWER_MAX)
        .read_to_end(&mut answer)
        .await
        .map_err(fail)?;
    parse_answer(&answer)
}

fn parse_answer(answer: &[u8]) -> Result<PushOutcome, Error> {
    let split = answer
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or(Error::PushFailed)?;
    let (head, body) = (&answer[..split], &answer[split + 4..]);
    if !head.starts_with(b"HTTP/1.1 200") {
        return Err(Error::PushFailed);
    }
    PushResult::decode(body)
        .map(|r| r.outcome)
        .map_err(|_| Error::PushFailed)
}

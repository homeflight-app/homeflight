//! A test HTTP proxy in front of the relay that changes, cuts short, drops or repeats chosen pipe objects.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use super::start_relay_with;

/// What the proxy does to a chosen pipe object.
#[derive(Clone, Copy, Debug)]
pub enum Tamper {
    /// Flips one byte of the body the receiver gets.
    Flip,
    /// Cuts the body the receiver gets short.
    Cut,
    /// Answers nothing to the receiver's request.
    Drop,
    /// Sends the sender's `PUT` to the relay twice.
    Repeat,
}

#[derive(Default)]
struct Rules {
    gets: HashMap<u64, (Tamper, usize)>,
    repeats: HashMap<u64, usize>,
    seen: HashMap<u64, usize>,
}

impl Rules {
    fn get(&mut self, n: u64) -> Option<Tamper> {
        *self.seen.entry(n).or_default() += 1;
        let (how, left) = self.gets.get_mut(&n)?;
        if *left == 0 {
            return None;
        }
        *left -= 1;
        Some(*how)
    }

    fn repeat(&mut self, n: u64) -> bool {
        let Some(left) = self.repeats.get_mut(&n) else {
            return false;
        };
        if *left == 0 {
            return false;
        }
        *left -= 1;
        true
    }
}

/// A running proxy: homes use its URL as their relay.
pub struct Proxy {
    url: String,
    rules: Arc<Mutex<Rules>>,
}

impl Proxy {
    /// Starts a relay whose origin is this proxy, and the proxy in front of it.
    pub async fn start() -> Proxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let url = format!("http://{addr}");
        let relay = start_relay_with(Some(&url), |config| {
            config.limits.pipe_wait_secs = 3;
        })
        .await;
        let target: SocketAddr = relay.strip_prefix("http://").unwrap().parse().unwrap();
        let rules = Arc::new(Mutex::new(Rules::default()));
        let shared = Arc::clone(&rules);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, target, Arc::clone(&shared)));
            }
        });
        Proxy { url, rules }
    }

    /// The URL a home sets as its relay.
    #[must_use]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Applies `how` to object `n` the next `times` times it passes.
    pub fn tamper(&self, n: u64, how: Tamper, times: usize) {
        let mut rules = self.rules.lock().unwrap();
        match how {
            Tamper::Repeat => {
                rules.repeats.insert(n, times);
            }
            Tamper::Flip | Tamper::Cut | Tamper::Drop => {
                rules.gets.insert(n, (how, times));
            }
        }
    }

    /// Applies `how` to object `n` once.
    pub fn once(&self, n: u64, how: Tamper) {
        self.tamper(n, how, 1);
    }

    /// Applies `how` to every copy of object `n`.
    pub fn always(&self, n: u64, how: Tamper) {
        self.tamper(n, how, usize::MAX);
    }

    /// How many times the receiver got the bytes of object `n`.
    #[must_use]
    pub fn gets(&self, n: u64) -> usize {
        self.rules
            .lock()
            .unwrap()
            .seen
            .get(&n)
            .copied()
            .unwrap_or(0)
    }
}

struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl Conn {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            buf: Vec::new(),
        }
    }

    async fn more(&mut self) -> bool {
        let mut chunk = [0u8; 8192];
        match self.stream.read(&mut chunk).await {
            Ok(0) | Err(_) => false,
            Ok(n) => {
                self.buf.extend_from_slice(&chunk[..n]);
                true
            }
        }
    }

    async fn head(&mut self) -> Option<Vec<u8>> {
        loop {
            if let Some(at) = self.buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = self.buf[..at + 4].to_vec();
                self.buf.drain(..at + 4);
                return Some(head);
            }
            if !self.more().await {
                return None;
            }
        }
    }

    async fn take(&mut self, n: usize) -> Vec<u8> {
        while self.buf.len() < n && self.more().await {}
        let at = n.min(self.buf.len());
        let out = self.buf[..at].to_vec();
        self.buf.drain(..at);
        out
    }

    async fn write(&mut self, data: &[u8]) -> bool {
        self.stream.write_all(data).await.is_ok()
    }
}

struct RequestHead {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    raw: Vec<u8>,
}

fn parse_head(raw: &[u8]) -> Option<RequestHead> {
    let text = std::str::from_utf8(raw).ok()?;
    let mut lines = text.split("\r\n");
    let mut first = lines.next()?.split_whitespace();
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let mut headers = Vec::new();
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            headers.push((name.trim().to_owned(), value.trim().to_owned()));
        }
    }
    Some(RequestHead {
        method,
        path,
        headers,
        raw: raw.to_vec(),
    })
}

impl RequestHead {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn length(&self) -> usize {
        self.header("content-length")
            .and_then(|v| v.parse().ok())
            .unwrap_or(0)
    }

    fn pipe_n(&self) -> Option<u64> {
        let path = self.path.split('?').next()?;
        let mut parts = path.strip_prefix("/v1/pipe/")?.split('/');
        parts.next()?;
        parts.next()?;
        parts.next()?.parse().ok()
    }
}

struct Reply {
    status: u16,
    length: Option<usize>,
}

fn parse_reply(head: &[u8]) -> Option<Reply> {
    let text = std::str::from_utf8(head).ok()?;
    let mut lines = text.split("\r\n");
    let status = lines.next()?.split_whitespace().nth(1)?.parse().ok()?;
    let mut length = None;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if name.trim().eq_ignore_ascii_case("content-length") {
            length = value.trim().parse().ok();
        }
    }
    Some(Reply { status, length })
}

fn request(head: &RequestHead, body: &[u8]) -> Vec<u8> {
    let mut out = format!("{} {} HTTP/1.1\r\n", head.method, head.path).into_bytes();
    for (name, value) in &head.headers {
        if !name.eq_ignore_ascii_case("connection") {
            out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
        }
    }
    out.extend_from_slice(b"Connection: close\r\n\r\n");
    out.extend_from_slice(body);
    out
}

fn close_head(head: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(head);
    let mut lines = text.split("\r\n");
    let mut out = String::new();
    if let Some(first) = lines.next() {
        out.push_str(first);
        out.push_str("\r\n");
    }
    for line in lines {
        let connection = line
            .split_once(':')
            .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case("connection"));
        if line.is_empty() || connection {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    out.push_str("Connection: close\r\n\r\n");
    out.into_bytes()
}

async fn reply_body(conn: &mut Conn, reply: &Reply, method: &str) -> Vec<u8> {
    if method == "HEAD" || matches!(reply.status, 101 | 204 | 304) {
        return Vec::new();
    }
    if let Some(n) = reply.length {
        return conn.take(n).await;
    }
    while conn.more().await {}
    std::mem::take(&mut conn.buf)
}

async fn exchange(request: &[u8], target: SocketAddr, method: &str) -> Option<(Vec<u8>, Vec<u8>)> {
    let stream = TcpStream::connect(target).await.ok()?;
    let mut relay = Conn::new(stream);
    if !relay.write(request).await {
        return None;
    }
    let head = relay.head().await?;
    let reply = parse_reply(&head)?;
    let body = reply_body(&mut relay, &reply, method).await;
    Some((head, body))
}

async fn tunnel(client: &mut Conn, request: &[u8], target: SocketAddr) {
    let Ok(stream) = TcpStream::connect(target).await else {
        return;
    };
    let mut relay = Conn::new(stream);
    if !relay.write(request).await {
        return;
    }
    let Some(answer) = relay.head().await else {
        return;
    };
    if !client.write(&answer).await {
        return;
    }
    let left = std::mem::take(&mut relay.buf);
    if !left.is_empty() && !client.write(&left).await {
        return;
    }
    let early = std::mem::take(&mut client.buf);
    if !early.is_empty() && !relay.write(&early).await {
        return;
    }
    let _ = tokio::io::copy_bidirectional(&mut client.stream, &mut relay.stream).await;
}

async fn serve(stream: TcpStream, target: SocketAddr, rules: Arc<Mutex<Rules>>) {
    let mut client = Conn::new(stream);
    let Some(raw) = client.head().await else {
        return;
    };
    let Some(head) = parse_head(&raw) else {
        return;
    };
    if head.header("upgrade").is_some() {
        tunnel(&mut client, &raw, target).await;
        return;
    }
    let body = client.take(head.length()).await;
    let req = request(&head, &body);
    let Some((answer, mut data)) = exchange(&req, target, &head.method).await else {
        return;
    };
    // A tamper is spent only where it does something: on an object the relay took or gave.
    let status = parse_reply(&answer).map_or(0, |r| r.status);
    let n = head.pipe_n().filter(|_| (200..300).contains(&status));
    if head.method == "PUT" && n.is_some_and(|n| rules.lock().unwrap().repeat(n)) {
        let _ = exchange(&req, target, &head.method).await;
    }
    let got = n.filter(|_| head.method == "GET" && !data.is_empty());
    let tamper = got.and_then(|n| rules.lock().unwrap().get(n));
    match tamper {
        Some(Tamper::Drop) => return,
        Some(Tamper::Flip) => {
            if let Some(byte) = data.first_mut() {
                *byte ^= 0xff;
            }
        }
        Some(Tamper::Cut) => data.truncate(data.len() / 2),
        _ => {}
    }
    if client.write(&close_head(&answer)).await {
        let _ = client.write(&data).await;
    }
}

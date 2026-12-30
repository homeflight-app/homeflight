//! The binary ends by itself on SIGTERM. As the first process of a container it must ask for that signal, or
//! the system drops it and Podman kills the service ten seconds later.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Running(Child, SocketAddr);

impl Drop for Running {
    fn drop(&mut self) {
        _ = self.0.kill();
        _ = self.0.wait();
    }
}

/// The free port may be taken by another program before the relay has it: the relay ends then, and another is tried.
fn start(name: &str) -> Running {
    loop {
        let mut running = start_once(name);
        std::thread::sleep(Duration::from_millis(200));
        if running.0.try_wait().unwrap().is_none() {
            return running;
        }
    }
}

fn start_once(name: &str) -> Running {
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let file =
        std::env::temp_dir().join(format!("hf-relay-stop-{name}-{}.toml", std::process::id()));
    std::fs::write(&file, format!("dev = true\nlisten = \"{addr}\"\n")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_hf-relay"))
        .arg("--config")
        .arg(&file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut running = Running(child, addr);
    while TcpStream::connect(addr).is_err() && running.0.try_wait().unwrap().is_none() {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::fs::remove_file(file).unwrap();
    running
}

fn terminate(running: &Running) {
    let pid = running.0.id().to_string();
    assert!(
        Command::new("kill")
            .args(["-TERM", &pid])
            .status()
            .unwrap()
            .success()
    );
}

/// A wake whose body does not end; the route needs a token before it reads one.
fn open_request(addr: SocketAddr) -> TcpStream {
    let mut request = TcpStream::connect(addr).unwrap();
    let head = format!(
        "POST /v1/wake/{} HTTP/1.1\r\nhost: x\r\nhf-token: {}\r\ncontent-length: 4\r\n\r\nno",
        "0".repeat(32),
        "A".repeat(43)
    );
    request.write_all(head.as_bytes()).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    request
}

#[test]
fn a_request_under_way_is_answered_and_then_it_ends_well() {
    let mut running = start("answer");
    let mut request = open_request(running.1);
    terminate(&running);
    std::thread::sleep(Duration::from_millis(200));
    request.write_all(b"no").unwrap();
    let mut answer = Vec::new();
    request.read_to_end(&mut answer).unwrap();
    assert!(answer.starts_with(b"HTTP/1.1 400"), "{answer:?}");
    assert_eq!(running.0.wait().unwrap().code(), Some(0));
}

#[test]
fn neither_a_live_connection_nor_a_request_that_never_ends_holds_it() {
    let mut running = start("bound");
    let mut live = TcpStream::connect(running.1).unwrap();
    live.write_all(
        b"GET /v1/live HTTP/1.1\r\nhost: x\r\nconnection: upgrade\r\nupgrade: websocket\r\n\
          sec-websocket-version: 13\r\nsec-websocket-protocol: homeflight.v1\r\nsec-websocket-key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n",
    )
    .unwrap();
    let mut first = [0; 12];
    live.read_exact(&mut first).unwrap();
    assert_eq!(&first, b"HTTP/1.1 101");
    let request = open_request(running.1);
    let asked = Instant::now();
    terminate(&running);
    assert_eq!(running.0.wait().unwrap().code(), Some(0));
    let took = asked.elapsed();
    assert!(
        took > Duration::from_secs(2),
        "the request had its time: {took:?}"
    );
    assert!(
        took < Duration::from_secs(8),
        "Podman kills after 10 s: {took:?}"
    );
    drop(request);
}

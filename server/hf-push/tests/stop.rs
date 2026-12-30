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

fn start(name: &str) -> Running {
    let addr = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap();
    let file =
        std::env::temp_dir().join(format!("hf-push-stop-{name}-{}.toml", std::process::id()));
    std::fs::write(&file, format!("dev = true\nlisten = \"{addr}\"\n")).unwrap();
    let child = Command::new(env!("CARGO_BIN_EXE_hf-push"))
        .arg("--config")
        .arg(&file)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let running = Running(child, addr);
    while TcpStream::connect(addr).is_err() {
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

#[test]
fn a_request_under_way_is_answered_and_then_it_ends_well() {
    let mut running = start("answer");
    let mut request = TcpStream::connect(running.1).unwrap();
    request
        .write_all(b"POST /push HTTP/1.1\r\nhost: x\r\ncontent-length: 4\r\n\r\nno")
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    terminate(&running);
    std::thread::sleep(Duration::from_millis(200));
    request.write_all(b"no").unwrap();
    let mut answer = String::new();
    request.read_to_string(&mut answer).unwrap();
    assert!(answer.starts_with("HTTP/1.1 400"), "{answer:?}");
    assert_eq!(running.0.wait().unwrap().code(), Some(0));
}

#[test]
fn a_request_that_never_ends_does_not_hold_it() {
    let mut running = start("bound");
    let mut request = TcpStream::connect(running.1).unwrap();
    request
        .write_all(b"POST /push HTTP/1.1\r\nhost: x\r\ncontent-length: 4\r\n\r\nno")
        .unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let asked = Instant::now();
    terminate(&running);
    assert_eq!(running.0.wait().unwrap().code(), Some(0));
    let took = asked.elapsed();
    assert!(
        took < Duration::from_secs(8),
        "Podman kills after 10 s: {took:?}"
    );
}

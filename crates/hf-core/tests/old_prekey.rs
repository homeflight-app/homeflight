//! Two paired homes that have not met for about two weeks, on one network and with a relay that does not
//! help: the prekey each holds of the other lasts less than the day an answer needs, or is over.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{delivered, needs_multicast, options, paired_cores, run_child, until};
use hf_core::Error;
use hf_core::api::{Core, FileSource};
use hf_core::state::State;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// Where the child leaves the two homes and the address of their relay.
const MADE: &str = "HF_TEST_OLD_PAIR";

/// Between 13 and 14 days, in seconds: too little left for the day an envelope is given.
const ALMOST: u64 = 13 * 24 * 3600 + 12 * 3600;
/// The prekey is over.
const EXPIRED: u64 = 15 * 24 * 3600;

/// What stands where the relay was.
#[derive(Clone, Copy)]
enum There {
    Nothing,
    /// Takes the connection and says nothing.
    Silent,
    /// Closes it at once.
    Refuses,
    /// `502 Bad Gateway`.
    Errors,
}

/// Not a test of its own: the process that pairs two homes at an old clock.
#[tokio::test(flavor = "multi_thread")]
async fn pairs_in_the_past() {
    let Some(dir) = std::env::var_os(MADE).map(PathBuf::from) else {
        return;
    };
    let (a, b, relay) = paired_cores().await;
    std::fs::write(dir.join("relay"), relay.server.addr.to_string()).unwrap();
    drop((a, b));
    for name in ["a", "b"] {
        std::fs::rename(relay.homes.path().join(name), dir.join(name)).unwrap();
    }
}

async fn stand_in(addr: SocketAddr, there: There) {
    if matches!(there, There::Nothing) {
        return;
    }
    let listener = TcpListener::bind(addr).await.unwrap();
    tokio::spawn(async move {
        let mut open = Vec::new();
        while let Ok((mut stream, _)) = listener.accept().await {
            match there {
                There::Silent => open.push(stream),
                There::Errors => {
                    let _ = stream.read(&mut [0u8; 1024]).await;
                    let error = b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(error).await;
                }
                There::Refuses | There::Nothing => {}
            }
        }
    });
}

fn open(home: &Path) -> Core {
    Core::open(options(home).0).unwrap()
}

/// Two homes paired `age` seconds ago, opened now and not started.
async fn apart(age: u64, there: There) -> (Core, Core, TempDir) {
    let made = TempDir::new().unwrap();
    let dir = made.path().to_owned();
    let offset = format!("-{age}");
    let past = dir.clone();
    tokio::task::spawn_blocking(move || {
        let envs = [
            (MADE, past.to_str().unwrap()),
            ("HF_CLI_TEST_NOW_OFFSET", offset.as_str()),
        ];
        run_child("pairs_in_the_past", &envs);
    })
    .await
    .unwrap();
    let addr = std::fs::read_to_string(dir.join("relay")).unwrap();
    stand_in(addr.parse().unwrap(), there).await;
    (open(&dir.join("a")), open(&dir.join("b")), made)
}

/// Lets the two homes find each other and sends a file from one to the other.
async fn arrives(name: &str, age: u64, there: There) {
    if !needs_multicast(name).await {
        return;
    }
    let (a, b, made) = apart(age, there).await;
    let dir = made.path();
    a.start().await;
    b.start().await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let path = dir.join("holiday.txt");
    std::fs::write(&path, name).unwrap();
    let tapped = Instant::now();
    let sent = a.send_files("b", vec![FileSource::Path(path)]).await;
    let id = sent.unwrap_or_else(|e| panic!("not sent after {:?}: {e}", tapped.elapsed()));
    until(&a, &id, delivered).await;
    let took = tapped.elapsed();
    assert!(took < Duration::from_secs(6), "took {took:?}");
    let got = std::fs::read_to_string(dir.join("b/inbox/holiday.txt"));
    assert_eq!(got.unwrap(), name);
    a.stop().await;
    b.stop().await;
}

/// `b` has `change`d what it knows of `a`: `a` learns no prekey and gets today's error, in time.
async fn learns_nothing(name: &str, change: impl FnOnce(&mut State) + Send) {
    if !needs_multicast(name).await {
        return;
    }
    let (a, b, made) = apart(EXPIRED, There::Refuses).await;
    b.edit_state(change).await.unwrap();
    a.start().await;
    b.start().await;
    tokio::time::sleep(Duration::from_secs(8)).await;
    let path = made.path().join("holiday.txt");
    std::fs::write(&path, name).unwrap();
    let tapped = Instant::now();
    let sent = a.send_files("b", vec![FileSource::Path(path)]).await;
    assert!(matches!(sent, Err(Error::Relay(_))), "{sent:?}");
    assert!(tapped.elapsed() < Duration::from_secs(15));
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_removed_while_its_prekey_is_awaited_does_not_come_back() {
    if !needs_multicast("a_device_removed_while_its_prekey_is_awaited_does_not_come_back").await {
        return;
    }
    let (a, b, made) = apart(EXPIRED, There::Refuses).await;
    a.start().await;
    let path = made.path().join("holiday.txt");
    std::fs::write(&path, "sea").unwrap();
    let sender = a.clone();
    let sent = tokio::spawn(async move {
        let files = vec![FileSource::Path(path)];
        sender.send_files("b", files).await
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(!sent.is_finished(), "nobody was waited for");
    // Nothing else waits meanwhile.
    let removed = a.edit_state(|a| a.devices.clear());
    let removed = tokio::time::timeout(Duration::from_secs(1), removed).await;
    removed.expect("the state is held").unwrap();
    b.start().await;
    let sent = sent.await.unwrap();
    // It answered, and is not known any more.
    assert!(matches!(sent, Err(Error::Usage(_))), "{sent:?}");
    assert!(a.destinations().is_empty());
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_device_learns_no_prekey() {
    learns_nothing("a_removed_device_learns_no_prekey", |b| b.devices.clear()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ended_relation_learns_no_prekey() {
    let end = |b: &mut State| b.devices[0].ended_by_peer = true;
    learns_nothing("an_ended_relation_learns_no_prekey", end).await;
}

macro_rules! cases {
    ($($name:ident: $age:expr, $there:expr;)*) => {$(
        #[tokio::test(flavor = "multi_thread")]
        async fn $name() {
            arrives(stringify!($name), $age, $there).await;
        }
    )*};
}

cases! {
    an_almost_old_prekey_with_no_relay: ALMOST, There::Nothing;
    an_almost_old_prekey_with_a_silent_relay: ALMOST, There::Silent;
    an_almost_old_prekey_with_a_relay_that_refuses: ALMOST, There::Refuses;
    an_almost_old_prekey_with_a_relay_of_errors: ALMOST, There::Errors;
    an_expired_prekey_with_no_relay: EXPIRED, There::Nothing;
    an_expired_prekey_with_a_silent_relay: EXPIRED, There::Silent;
    an_expired_prekey_with_a_relay_that_refuses: EXPIRED, There::Refuses;
    an_expired_prekey_with_a_relay_of_errors: EXPIRED, There::Errors;
    // What is wrong above is the age: the same with a younger one arrives.
    a_prekey_of_ten_days_with_a_silent_relay: 10 * 24 * 3600, There::Silent;
}

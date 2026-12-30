//! `stop` in the middle of a big file ends soon, and after the next start the file arrives, once.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{
    CHILD, Relay, Restartable, delivered, needs_multicast, options, paired_cores_on, pipe_only,
};
use common::{run_child, state_of, until};
use hf_core::api::{Core, FileSource};
use hf_delivery::SendState;
use tokio::time::{sleep, timeout};

const MB: usize = 1024 * 1024;
/// Seconds. With `--release` and `CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS=true` it takes a tenth of one.
const LIMIT: u64 = 15;

/// `a`, `b` and the send between them, at 30 %.
async fn sending(pipe: bool) -> (Core, Core, Relay, String) {
    let server = Restartable::start_with_quota(Some(1 << 40));
    let (a, b, relay) = paired_cores_on(server).await;
    if pipe {
        for core in [&a, &b] {
            pipe_only(core, &relay.server.url).await;
        }
    }
    a.start().await;
    b.start().await;
    while relay.server.live_connections() < 2 {
        sleep(Duration::from_millis(20)).await;
    }
    sleep(Duration::from_secs(3)).await;
    let path = relay.homes.path().join("big");
    fs::write(&path, vec![7u8; 96 * MB]).unwrap();
    let files = vec![FileSource::Path(path)];
    let id = a.send_files("b", files).await.unwrap();
    until(&a, &id, |s| matches!(s, SendState::Sending(30..))).await;
    (a, b, relay, id)
}

fn files_in(dir: &Path) -> usize {
    let files = fs::read_dir(dir).into_iter().flatten();
    files
        .filter(|f| f.as_ref().unwrap().path().is_file())
        .count()
}

/// Stops the receiver, or the sender, once the file is at 30 %, and starts it again; by the pipe or not.
async fn stopped(receiver: bool, pipe: bool) {
    let (a, b, relay, id) = sending(pipe).await;
    let of = |core: &Core| {
        let moved = core.diagnostics();
        (moved.direct_bytes, moved.relay_bytes)
    };
    assert_eq!(of(&a).0 == 0, pipe, "{:?}", of(&a));
    let (direct, relayed) = of(&b);
    let (home, who) = if receiver { ("b", &b) } else { ("a", &a) };
    let start = Instant::now();
    who.stop().await;
    let took = start.elapsed();
    let (state, now) = (state_of(&a, &id), of(&b));
    let more = now.0 + now.1 - direct - relayed;
    eprintln!("receiver {receiver}, pipe {pipe}: {took:?}, {more} bytes more, {state:?}");
    let inbox = relay.homes.path().join("b/inbox");
    // The object being served, whose check takes seconds in a debug build, and one already here.
    assert!(
        more <= 2 * 17 * MB as u64,
        "went on receiving: {more} bytes"
    );
    assert!(took < Duration::from_secs(LIMIT), "{took:?}");
    let ended = matches!(state, SendState::Declined(_) | SendState::Failed(..));
    assert!(
        !ended && !delivered(&state) && files_in(&inbox) == 0,
        "{state:?}"
    );
    // The home is free for another process.
    let home = relay.homes.path().join(home);
    let (a, b) = if receiver {
        drop(b);
        (a, Core::open(options(&home).0).unwrap())
    } else {
        drop(a);
        (Core::open(options(&home).0).unwrap(), b)
    };
    a.start().await;
    b.start().await;
    // The rest takes a debug build almost a minute on a machine that does nothing else.
    let arrived = async {
        while !delivered(&state_of(&a, &id)) {
            sleep(Duration::from_millis(50)).await;
        }
    };
    let arrived = timeout(Duration::from_mins(2), arrived).await;
    assert!(arrived.is_ok(), "stays {:?}", state_of(&a, &id));
    assert_eq!(files_in(&inbox), 1);
    a.stop().await;
    b.stop().await;
}

async fn both_ways(name: &str, receiver: bool) {
    if std::env::var_os(CHILD).is_none() {
        run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
        if needs_multicast(name).await {
            stopped(receiver, false).await;
        }
        return;
    }
    stopped(receiver, true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_receiver_stops_in_the_middle() {
    both_ways("a_receiver_stops_in_the_middle", true).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sender_stops_in_the_middle() {
    both_ways("a_sender_stops_in_the_middle", false).await;
}

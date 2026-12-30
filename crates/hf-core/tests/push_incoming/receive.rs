//! `receive_now`, through an in-process relay with the direct paths off.

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use hf_core::api::Core;

use super::common::{CHILD, Relay, fake_receiver, paired_cores, pipe_only, run_child, send};
use super::fake::{Fake, tid};

/// Whether this is the child that runs the test; if not, runs it in one.
fn in_child(name: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    run_child(
        &format!("receive::{name}"),
        &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")],
    );
    false
}

async fn paired() -> (Core, Core, Relay) {
    let (a, b, relay) = paired_cores().await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    (a, b, relay)
}

/// Whether the service runs: a send without it is refused saying so.
async fn running(core: &Core) -> bool {
    let refused = core.send_files("nobody", vec![]).await.unwrap_err();
    !refused.to_string().contains("start the service")
}

/// Waits, at most 30 s, until `core` is connected to its relay.
async fn connected(core: &Core) {
    let wait = async {
        while !core.diagnostics().relay_connected {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("connected");
}

fn receiving(core: &Core, seconds: u32) -> tokio::task::JoinHandle<u32> {
    let core = core.clone();
    tokio::spawn(async move { core.receive_now(seconds).await })
}

/// What `call` returns, at most `secs` later.
async fn within(secs: u64, call: tokio::task::JoinHandle<u32>) -> u32 {
    tokio::time::timeout(Duration::from_secs(secs), call)
        .await
        .expect("returned in time")
        .unwrap()
}

/// The mailbox of the device at `home`, played by hand.
async fn fake(home: &Path) -> Fake {
    let (state, inbox) = fake_receiver(home).await;
    Fake { state, inbox }
}

#[tokio::test(flavor = "multi_thread")]
async fn receive_now_returns_after_the_transfer() {
    if !in_child("receive_now_returns_after_the_transfer") {
        return;
    }
    let (a, b, relay) = paired().await;
    let home_b = relay.homes.path().join("b");
    // The head and one chunk of a real send, taken in b's place.
    let mut silent = fake(&home_b).await;
    a.start().await;
    let (id, _) = send(&relay, &a, "file").await;
    let mut objects = Vec::new();
    while objects.len() < 2 {
        let (transfer, n, bytes) = silent.next().await;
        if transfer == tid(&id) {
            assert_eq!(n, objects.len() as u64);
            objects.push(bytes);
        }
    }
    a.stop().await;
    silent.inbox.close().await;

    let call = receiving(&b, 120);
    connected(&b).await;
    // Put in the pipe at once, as after a wake: a send of `a` first tries the direct path for 10 s.
    let mailbox = fake(&relay.homes.path().join("a")).await;
    for (n, bytes) in (0..).zip(&objects) {
        mailbox.put("b", tid(&id), n, bytes).await;
    }
    assert_eq!(within(60, call).await, 1);
    assert_eq!(fs::read(home_b.join("inbox/file")).unwrap(), b"file");
    assert!(!running(&b).await);
    mailbox.inbox.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_tries_the_direct_path_first_is_received() {
    if !in_child("a_send_that_tries_the_direct_path_first_is_received") {
        return;
    }
    let (a, b, relay) = paired().await;
    a.start().await;
    connected(&a).await;
    let call = receiving(&b, 120);
    connected(&b).await;
    send(&relay, &a, "file").await;
    assert_eq!(within(60, call).await, 1);
    let file = relay.homes.path().join("b/inbox/file");
    assert_eq!(fs::read(file).unwrap(), b"file");
    assert!(!running(&b).await);
    a.stop().await;
}

#[tokio::test]
async fn it_ends_soon_with_nothing_to_receive() {
    if !in_child("it_ends_soon_with_nothing_to_receive") {
        return;
    }
    let (_a, b, _relay) = paired().await;
    let started = Instant::now();
    assert_eq!(b.receive_now(0).await, 0);
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(within(45, receiving(&b, u32::MAX)).await, 0);
    assert!(started.elapsed() >= Duration::from_secs(15));
    assert!(!running(&b).await);
}

#[tokio::test]
async fn a_running_service_is_left_running() {
    if !in_child("a_running_service_is_left_running") {
        return;
    }
    let (_a, b, _relay) = paired().await;
    b.start().await;
    assert_eq!(b.receive_now(1).await, 0);
    assert!(running(&b).await);
    b.stop().await;
}

#[tokio::test]
async fn a_start_during_it_keeps_the_service() {
    if !in_child("a_start_during_it_keeps_the_service") {
        return;
    }
    let (_a, b, _relay) = paired().await;
    // The time counts from the call: iroh took 5 s to bind on the Windows PC, before the relay opened.
    let call = receiving(&b, if cfg!(windows) { 10 } else { 2 });
    connected(&b).await;
    b.start().await;
    assert_eq!(within(30, call).await, 0);
    assert!(running(&b).await);
    b.stop().await;
}

#[tokio::test]
async fn the_first_of_two_to_end_does_not_stop_the_other() {
    if !in_child("the_first_of_two_to_end_does_not_stop_the_other") {
        return;
    }
    let (_a, b, _relay) = paired().await;
    let long = receiving(&b, 60);
    connected(&b).await;
    assert_eq!(b.receive_now(1).await, 0);
    assert!(!long.is_finished());
    assert!(running(&b).await);
    assert_eq!(within(45, long).await, 0);
    assert!(!running(&b).await);
}

#[tokio::test]
async fn a_stop_during_it_ends_it() {
    if !in_child("a_stop_during_it_ends_it") {
        return;
    }
    let (_a, b, _relay) = paired().await;
    let call = receiving(&b, 60);
    connected(&b).await;
    b.stop().await;
    assert_eq!(within(3, call).await, 0);
    assert!(!running(&b).await);
}

#[tokio::test]
async fn a_dropped_call_leaves_no_service_and_a_start_then_wins() {
    if !in_child("a_dropped_call_leaves_no_service_and_a_start_then_wins") {
        return;
    }
    let (_a, b, _relay) = paired().await;
    let call = receiving(&b, 60);
    connected(&b).await;
    call.abort();
    let gone = async {
        while running(&b).await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(3), gone)
        .await
        .expect("stopped");
    // A `start` at different moments of the teardown.
    for yields in [0, 1, 2, 5, 20] {
        let call = receiving(&b, 60);
        connected(&b).await;
        call.abort();
        for _ in 0..yields {
            tokio::task::yield_now().await;
        }
        b.start().await;
        // Past the next look of the dropped call.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(running(&b).await, "start after {yields} yields");
        connected(&b).await;
        b.stop().await;
    }
}

#[tokio::test]
async fn with_no_relay_answering_it_lasts_its_seconds() {
    if !in_child("with_no_relay_answering_it_lasts_its_seconds") {
        return;
    }
    let (_a, b, mut relay) = paired().await;
    relay.server.stop();
    let started = Instant::now();
    assert_eq!(within(30, receiving(&b, 7)).await, 0);
    assert!(started.elapsed() >= Duration::from_secs(7));
    assert!(!running(&b).await);
}

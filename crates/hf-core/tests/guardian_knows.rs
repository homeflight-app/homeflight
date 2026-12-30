//! `a` is paired with `b` and `c`, which do not know each other: `c` cannot keep what goes to `b`, so it
//! is not promised, and the send is in `b` seconds after it is on. All with the queue's real waits.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[allow(dead_code)]
#[path = "guardian_send/fake.rs"]
mod fake;

use std::fs;
use std::time::{Duration, Instant};

use common::trio::{Trio, trio_apart};
use common::{WAITING, delivered, paired_cores, state_of, until};
use fake::Fake;
use hf_core::api::{Core, FileSource};
use hf_delivery::SendState;

/// What a target that is back may wait, at the most.
const SECONDS: Duration = Duration::from_secs(10);

async fn send_to_b(t: &Trio) -> String {
    let path = t.homes.path().join("file");
    fs::write(&path, "hello").unwrap();
    t.a.send_files("b", vec![FileSource::Path(path)])
        .await
        .unwrap()
}

/// Waits until the send `id` is delivered.
async fn in_seconds(a: &Core, id: &str) {
    let done = tokio::time::timeout(SECONDS, until(a, id, delivered)).await;
    assert!(done.is_ok(), "not within 10 s: {:?}", state_of(a, id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_that_does_not_know_the_target_is_not_promised() {
    let t = trio_apart().await;
    t.c.start().await;
    t.a.start().await;
    // `c` is connected, and offered as soon as `a` sees it.
    let until = Instant::now() + Duration::from_secs(8);
    while Instant::now() < until {
        let forecast = t.a.forecast("b", 5).await.unwrap();
        assert_eq!(forecast.phrases[0].key, "plan.off_sent_when_on");
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let id = send_to_b(&t).await;
    common::until(&t.a, &id, |s| *s == WAITING).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(state_of(&t.a, &id), WAITING);
    t.b.start().await;
    in_seconds(&t.a, &id).await;
    for core in [&t.a, &t.b, &t.c] {
        core.stop().await;
    }
}

/// A guardian of an older version does not answer whether it knows the target: it is asked to hold, and
/// what it says counts.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_does_not_say_is_asked_to_hold_with_no_promise() {
    let t = trio_apart().await;
    let mut c = Fake::new(&t, "c").await;
    t.a.start().await;
    let id = send_to_b(&t).await;
    let hold = tokio::time::timeout(Duration::from_secs(40), c.hold()).await;
    let forecast = t.a.forecast("b", 5).await.unwrap();
    assert_eq!(forecast.phrases[0].key, "plan.off_sent_when_on");
    c.keep(&hold.expect("a hold")).await;
    until(&t.a, &id, |s| *s == SendState::HeldBy("c".into())).await;
    let forecast = t.a.forecast("b", 5).await.unwrap();
    assert_eq!(forecast.phrases[0].key, "plan.held_by_guardian");
    // The guardian has it: the system is given nothing to upload.
    assert!(t.a.pipe_requests(&id).is_empty());
    t.a.stop().await;
}

/// `a` sent with `b` off, the system took the send, and `b` came back meanwhile.
async fn with_the_system() -> (Core, Core, common::Relay, String, usize) {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    let (id, _) = common::send(&relay, &a, "file").await;
    until(&a, &id, |s| *s == WAITING).await;
    let puts = a.pipe_requests(&id).len();
    assert_eq!(puts, 2);
    b.start().await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!delivered(&state_of(&a, &id)), "the system has it");
    (a, b, relay, id, puts)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_goes_at_once_when_the_uploads_of_the_system_fail() {
    let (a, b, _relay, id, puts) = with_the_system().await;
    for n in 0..puts as u64 {
        a.pipe_done(&id, n, true, 404).await;
    }
    in_seconds(&a, &id).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_goes_at_once_when_the_system_has_no_upload_left() {
    let (a, b, _relay, id, _) = with_the_system().await;
    a.pipe_idle(&id);
    in_seconds(&a, &id).await;
    a.stop().await;
    b.stop().await;
}

//! A wake the phone answered serves no other send: the next one rings at once (wire §8.8).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::push::{Asleep, peer};
use common::{CHILD, delivered, run_child, state_of, until};
use hf_core::api::{Core, FileSource, Platform, PushShown, receive_small};
use hf_core::vault::FileVault;
use hf_delivery::{SendState, WaitReason};
use hf_proto::push::{PushOutcome, PushRequest};

const OPENS: SendState = SendState::Waiting(WaitReason::OpensApp);
const TAP: SendState = SendState::Waiting(WaitReason::Tap);
/// More than an iPhone's notification extension downloads by itself.
const LARGE: usize = 9 << 20;
/// Less than the queue's own next look.
const SOON: Duration = Duration::from_secs(20);

/// A PC and an iPhone that sleeps.
async fn iphone() -> Asleep {
    Asleep::between(2, Platform::Linux, Platform::Ios).await
}

async fn send_large(pair: &Asleep, name: &str) -> String {
    let file = pair.homes.path().join(name);
    fs::write(&file, vec![7; LARGE]).unwrap();
    let to = peer(&pair.pc_home()).identity;
    pair.pc
        .send_files(&to, vec![FileSource::Path(file)])
        .await
        .unwrap()
}

/// The next wake, which must come [`SOON`].
async fn rings(pair: &mut Asleep) -> PushRequest {
    let next = tokio::time::timeout(SOON, pair.push.seen.recv()).await;
    next.expect("a wake of its own").unwrap()
}

async fn silent(pair: &mut Asleep) {
    let next = tokio::time::timeout(SOON, pair.push.seen.recv()).await;
    assert!(next.is_err(), "rang again");
}

/// The phone wakes, takes the send `id` and sleeps again.
async fn answers(pair: &Asleep, id: &str) {
    pair.phone.start().await;
    until(&pair.pc, id, delivered).await;
    pair.phone.stop().await;
    // The relay sees the connection gone.
    tokio::time::sleep(Duration::from_secs(1)).await;
}

/// The bytes the notice of `wake` tells of, and whether it asks for a tap.
async fn told(pair: &Asleep, wake: PushRequest) -> (u64, bool) {
    let shown = pair.phone.on_push(&wake.notice.unwrap()).await;
    let PushShown::Notice { bytes, fetch, .. } = shown else {
        panic!("not a notice");
    };
    (bytes, !fetch)
}

/// Changes every send of `wakes.json`.
fn edit(home: &Path, change: impl Fn(&mut serde_json::Map<String, serde_json::Value>)) {
    let path = home.join("wakes.json");
    let mut log: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for woken in log["sends"].as_object_mut().unwrap().values_mut() {
        change(woken.as_object_mut().unwrap());
    }
    fs::write(&path, serde_json::to_vec(&log).unwrap()).unwrap();
}

/// `wakes.json` as the versions before this rule wrote it, `secs` later.
fn as_before(home: &Path, secs: u64) {
    edit(home, |woken| {
        woken.retain(|key, _| ["peer", "at", "tries", "ok"].contains(&key.as_str()));
        woken["at"] = (woken["at"].as_u64().unwrap() - secs).into();
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn each_send_to_a_phone_asleep_again_rings() {
    let mut pair = Asleep::new(30).await;
    let first = pair.send("one.jpg").await;
    pair.push.wake().await;
    answers(&pair, &first).await;
    let second = pair.send("two.jpg").await;
    rings(&mut pair).await;
    answers(&pair, &second).await;
    // The sender forgets nothing of it when it starts again.
    pair.pc.stop().await;
    pair.pc.start().await;
    let third = pair.send("three.jpg").await;
    rings(&mut pair).await;
    answers(&pair, &third).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wake_nobody_answered_is_not_repeated() {
    let mut pair = Asleep::new(2).await;
    pair.send("one.jpg").await;
    pair.push.wake().await;
    pair.pc.stop().await;
    as_before(&pair.pc_home(), 0);
    pair.pc.start().await;
    let second = pair.send("two.jpg").await;
    silent(&mut pair).await;
    answers(&pair, &second).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_send_rings_its_own_notice_and_a_small_one_after_it_too() {
    let mut pair = iphone().await;
    let photo = pair.send("one.jpg").await;
    pair.push.wake().await;
    answers(&pair, &photo).await;
    let video = send_large(&pair, "video.mov").await;
    let wake = rings(&mut pair).await;
    assert_eq!(told(&pair, wake).await, (LARGE as u64, true));
    until(&pair.pc, &video, |s| *s == TAP).await;
    // Nobody tapped: that notice fetches no photo.
    pair.send("two.jpg").await;
    let wake = rings(&mut pair).await;
    assert_eq!(told(&pair, wake).await, (7, false));
    assert_eq!(state_of(&pair.pc, &video), TAP);
}

#[tokio::test(flavor = "multi_thread")]
async fn many_large_sends_ring_three_times_and_the_others_do_not_say_so() {
    let mut pair = iphone().await;
    let mut ids = Vec::new();
    for n in 0..5 {
        ids.push(send_large(&pair, &format!("{n}.mov")).await);
    }
    for _ in 0..3 {
        pair.push.wake().await;
    }
    silent(&mut pair).await;
    for id in &ids {
        until(&pair.pc, id, |s| [TAP, OPENS].contains(s)).await;
    }
    let tap = ids.iter().filter(|id| state_of(&pair.pc, id) == TAP);
    assert_eq!(tap.count(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_notice_is_not_said_to_be_there() {
    let mut pair = iphone().await;
    let limited = PushOutcome::RateLimited;
    pair.push.outcomes.lock().unwrap().push_back(limited);
    let video = send_large(&pair, "video.mov").await;
    pair.push.wake().await;
    until(&pair.pc, &video, |s| *s == OPENS).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_left_out_of_a_shared_wake_rings_its_own() {
    let mut pair = Asleep::between(10, Platform::Linux, Platform::Ios).await;
    let first = pair.send("one.jpg").await;
    let second = pair.send("two.jpg").await;
    let wake = pair.push.wake().await;
    let home = pair.homes.path().join("phone");
    let gone = Core::open(common::options(&pair.homes.path().join("nobody")).0).unwrap();
    drop(std::mem::replace(&mut pair.phone, gone));
    // The notification extension takes the send of its notice, and only that one.
    let taken = |wake: PushRequest| {
        let vault = Arc::new(FileVault::new(home.join("master.key")));
        let inbox = home.join("inbox");
        let notice = wake.notice.unwrap();
        receive_small(home.clone(), inbox, vault, notice, 25, 24 << 20)
    };
    let one = taken(wake).await.id.expect("the first is taken");
    until(&pair.pc, &one, delivered).await;
    let wake = pair.push.wake().await;
    let two = taken(wake).await.id.expect("the second is taken");
    until(&pair.pc, &two, delivered).await;
    let mut both = [one, two];
    both.sort();
    let mut sent = [first, second];
    sent.sort();
    assert_eq!(both, sent);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_queue_looks_when_the_ten_minutes_end() {
    let mut pair = Asleep::new(2).await;
    pair.send("one.jpg").await;
    pair.push.wake().await;
    pair.pc.stop().await;
    as_before(&pair.pc_home(), 585);
    pair.pc.start().await;
    // The queue's own round comes 30 s after the start.
    let next = tokio::time::timeout(Duration::from_secs(27), pair.push.seen.recv()).await;
    next.expect("rung as soon as it may be");
}

/// The first try after the start waits 10 s for the direct path, and the ten minutes end 5 s into it.
#[tokio::test(flavor = "multi_thread")]
async fn a_ring_that_falls_due_during_a_try_comes_after_it() {
    let mut pair = Asleep::new(2).await;
    pair.send("one.jpg").await;
    pair.push.wake().await;
    pair.pc.stop().await;
    as_before(&pair.pc_home(), 595);
    pair.pc.start().await;
    rings(&mut pair).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_that_comes_and_never_takes_a_send_is_rung_three_times() {
    let mut pair = Asleep::new(2).await;
    let id = pair.send("one.jpg").await;
    for _ in 0..3 {
        rings(&mut pair).await;
        // The wake is counted once the relay has answered.
        tokio::time::sleep(Duration::from_secs(1)).await;
        pair.pc.stop().await;
        edit(&pair.pc_home(), |woken| {
            woken.insert("spent".into(), true.into());
        });
        pair.pc.start().await;
    }
    silent(&mut pair).await;
    until(&pair.pc, &id, |s| *s == OPENS).await;
}

/// Two sends to one sleeping phone do not make each other go again and again.
#[tokio::test(flavor = "multi_thread")]
async fn two_sends_to_a_sleeping_phone_rest_between_looks() {
    const TRIES: &str = "HF_TEST_TRIES";
    if std::env::var_os(CHILD).is_none() {
        let dir = tempfile::TempDir::new().unwrap();
        let tries = dir.path().join("tries");
        let envs = [(CHILD, "1"), (TRIES, tries.to_str().unwrap())];
        run_child("two_sends_to_a_sleeping_phone_rest_between_looks", &envs);
        return;
    }
    let mut pair = Asleep::between(2, Platform::Ios, Platform::Android).await;
    for name in ["1.jpg", "2.jpg"] {
        pair.send(name).await;
    }
    let _ = tokio::time::timeout(SOON, pair.push.seen.recv()).await;
    pair.pc.stop().await;
    // The phone may be rung again in seconds.
    as_before(&pair.pc_home(), 595);
    pair.pc.start().await;
    let count = || {
        let text = fs::read_to_string(std::env::var_os(TRIES).unwrap());
        text.unwrap_or_default().lines().count()
    };
    tokio::time::sleep(Duration::from_secs(40)).await;
    let before = count();
    tokio::time::sleep(Duration::from_mins(1)).await;
    let tries = count() - before;
    // Each once or twice, by the queue's clock.
    assert!(tries <= 5, "{tries} tries in a minute");
    pair.pc.stop().await;
}

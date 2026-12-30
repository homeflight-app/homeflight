//! The sender's queue: sends wait for their device, expire, and come back after a `stop`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::time::Duration;

use common::{
    CHILD, Relay, Steps, WAITING, delivered, no_spools, options, paired_cores, run_child, send,
    spools, state_of, until,
};
use hf_core::api::{Core, FileSource};
use hf_delivery::SendState;

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_an_off_peer_goes_out_when_it_starts() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_send_to_an_off_peer_goes_out_when_it_starts";
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_QUEUE_SECS", "1")]);
    }
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    let (id, _) = send(&relay, &a, "late").await;
    until(&a, &id, |s| *s == WAITING).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    b.start().await;
    until(&a, &id, delivered).await;
    no_spools(&relay.homes.path().join("a")).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_send_is_dropped() {
    if let Some(home) = std::env::var_os(CHILD) {
        let home = PathBuf::from(home);
        let core = Core::open(options(&home).0).unwrap();
        let id = core.transfers().remove(0).id;
        core.start().await;
        until(&core, &id, |s| matches!(s, SendState::Expired(_))).await;
        core.stop().await;
        assert_eq!(spools(&home), 0);
        return;
    }
    let (a, _b, relay) = paired_cores().await;
    a.start().await;
    let (id, _) = send(&relay, &a, "old").await;
    until(&a, &id, |s| *s == WAITING).await;
    a.stop().await;
    drop(a);
    let home = relay.homes.path().join("a");
    assert_eq!(spools(&home), 1);
    // The envelope lasts 7 days, not more.
    let later = (7 * 24 * 3600 + 60).to_string();
    let envs = [
        (CHILD, home.to_str().unwrap()),
        ("HF_CLI_TEST_NOW_OFFSET", later.as_str()),
    ];
    run_child("an_expired_send_is_dropped", &envs);
}

/// Three sends to `b`, which is off: two hold the turns, so the third is still `Preparing` when `a`
/// stops. Returns their ids and files.
async fn cut_off(relay: &Relay, a: Core) -> Vec<(String, PathBuf)> {
    a.start().await;
    let mut sends = Vec::new();
    for name in ["one", "two", "three"] {
        sends.push(send(relay, &a, name).await);
    }
    assert_eq!(state_of(&a, &sends[2].0), SendState::Preparing);
    a.stop().await;
    sends
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_cut_off_by_stop_is_queued_again() {
    let (a, b, relay) = paired_cores().await;
    let sends = cut_off(&relay, a).await;
    let home = relay.homes.path().join("a");
    let a = Core::open(options(&home).0).unwrap();
    b.start().await;
    a.start().await;
    assert_ne!(state_of(&a, &sends[2].0), SendState::Preparing);
    for (id, _) in &sends {
        until(&a, id, delivered).await;
    }
    a.stop().await;
    b.stop().await;
}

/// What was sealed is whole: the file may be another one, or gone.
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_off_send_goes_on_whatever_became_of_its_file() {
    let (a, b, relay) = paired_cores().await;
    let sends = cut_off(&relay, a).await;
    let (id, path) = &sends[2];
    fs::write(path, "something else").unwrap();
    fs::remove_file(&sends[1].1).unwrap();
    let a = Core::open(options(&relay.homes.path().join("a")).0).unwrap();
    b.start().await;
    a.start().await;
    for id in [id, &sends[1].0] {
        until(&a, id, delivered).await;
    }
    let got = relay.homes.path().join("b/inbox/three");
    assert_ne!(fs::read_to_string(got).unwrap(), "something else");
    a.stop().await;
    b.stop().await;
}

/// The receiver's folder of unfinished transfers.
fn partials(relay: &Relay) -> PathBuf {
    relay.homes.path().join("b/inbox/.homeflight-partial")
}

/// A send of a big file, told as far as its first progress.
async fn under_way(relay: &mut Relay, a: &Core) -> String {
    let path = relay.homes.path().join("big");
    fs::write(&path, vec![7u8; 64 * 1024 * 1024]).unwrap();
    let id = a
        .send_files("b", vec![FileSource::Path(path)])
        .await
        .unwrap();
    let events: &mut Steps = &mut relay.a_events;
    while !matches!(events.any_transfer().await.state, SendState::Sending(1..)) {}
    id
}

async fn eventually(wanted: impl Fn() -> bool) {
    let reached = async {
        while !wanted() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let done = tokio::time::timeout(Duration::from_mins(1), reached).await;
    done.expect("within 60 s");
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_reaches_the_receiver_and_frees_its_partials() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let id = under_way(&mut relay, &a).await;
    eventually(|| partials(&relay).exists()).await;
    a.cancel(&id).await.unwrap();
    let state = state_of(&a, &id);
    assert!(matches!(state, SendState::Cancelled(_)), "{state:?}");
    no_spools(&relay.homes.path().join("a")).await;
    eventually(|| !partials(&relay).exists()).await;
    assert!(!relay.homes.path().join("b/inbox/big").exists());
    assert!(a.cancel(&id).await.is_err(), "it already ended");
    assert!(a.retry(&id).await.is_err(), "it was not a failure");
    a.stop().await;
    b.stop().await;
}

/// The app quits before anybody hears it; the receiver comes back later.
#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_that_reached_nobody_goes_again_after_a_restart() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let id = under_way(&mut relay, &a).await;
    eventually(|| partials(&relay).exists()).await;
    b.stop().await;
    a.cancel(&id).await.unwrap();
    a.stop().await;
    drop(a);
    assert!(partials(&relay).exists());
    let a = Core::open(options(&relay.homes.path().join("a")).0).unwrap();
    a.start().await;
    b.start().await;
    eventually(|| !partials(&relay).exists()).await;
    let left = relay.homes.path().join("a/withdrawn.json");
    eventually(|| fs::read_to_string(&left).unwrap() == "[]").await;
    assert!(!relay.homes.path().join("b/inbox/big").exists());
    a.stop().await;
    b.stop().await;
}

/// The third send of [`cut_off`] with what was sealed lost: only its file, now another one, is left.
fn unsealed(relay: &Relay, (id, path): &(String, PathBuf)) {
    fs::remove_dir_all(relay.homes.path().join("a/outgoing").join(id)).unwrap();
    fs::write(path, "something else").unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn retry_makes_a_new_transfer() {
    let (a, b, relay) = paired_cores().await;
    let sends = cut_off(&relay, a).await;
    unsealed(&relay, &sends[2]);
    let id = &sends[2].0;
    let a = Core::open(options(&relay.homes.path().join("a")).0).unwrap();
    b.start().await;
    a.start().await;
    let new = a.retry(id).await.unwrap();
    assert_ne!(&new, id);
    let listed: Vec<String> = a.transfers().into_iter().map(|t| t.id).collect();
    assert!(listed.contains(&new) && !listed.contains(id), "{listed:?}");
    assert_eq!(listed.len(), 3);
    until(&a, &new, delivered).await;
    let got = relay.homes.path().join("b/inbox/three");
    assert_eq!(fs::read_to_string(got).unwrap(), "something else");
    a.stop().await;
    b.stop().await;
}

/// Two windows, or two taps before the list changes.
#[tokio::test(flavor = "multi_thread")]
async fn a_send_retried_twice_at_once_goes_out_once() {
    let (a, b, relay) = paired_cores().await;
    let sends = cut_off(&relay, a).await;
    unsealed(&relay, &sends[2]);
    let id = &sends[2].0;
    let a = Core::open(options(&relay.homes.path().join("a")).0).unwrap();
    a.start().await;
    let (one, two) = tokio::join!(a.retry(id), a.retry(id));
    assert!(one.is_ok() != two.is_ok(), "{one:?} {two:?}");
    assert_eq!(a.transfers().len(), 3);
    a.stop().await;
    drop(b);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_cut_while_sealing_can_be_retried() {
    if let Some(home) = std::env::var_os(CHILD) {
        let home = PathBuf::from(home);
        let (options, mut events) = options(&home);
        let core = Core::open(options).unwrap();
        core.start().await;
        let big = home.join("../big");
        let sending =
            tokio::spawn(async move { core.send_files("b", vec![FileSource::Path(big)]).await });
        // Listed as soon as the sealing starts: the process dies in the middle of it.
        assert_eq!(events.any_transfer().await.state, SendState::Preparing);
        assert!(!sending.is_finished());
        std::process::exit(0);
    }
    let (a, b, relay) = paired_cores().await;
    drop(a);
    let big = relay.homes.path().join("big");
    fs::File::create(&big)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();
    let home = relay.homes.path().join("a");
    let envs = [(CHILD, home.to_str().unwrap())];
    run_child("a_send_cut_while_sealing_can_be_retried", &envs);
    let a = Core::open(options(&home).0).unwrap();
    b.start().await;
    a.start().await;
    let id = a.transfers().remove(0).id;
    let state = state_of(&a, &id);
    assert!(matches!(state, SendState::Failed(..)), "{state:?}");
    let new = a.retry(&id).await.unwrap();
    until(&a, &new, delivered).await;
    let got = relay.homes.path().join("b/inbox/big");
    assert_eq!(fs::metadata(got).unwrap().len(), 64 * 1024 * 1024);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_cancelled_while_sealing_never_goes_out() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let big = relay.homes.path().join("big");
    fs::File::create(&big)
        .unwrap()
        .set_len(64 * 1024 * 1024)
        .unwrap();
    let sender = a.clone();
    let files = vec![FileSource::Path(big)];
    let sending = tokio::spawn(async move { sender.send_files("b", files).await });
    let listed = relay.a_events.any_transfer().await;
    assert_eq!(listed.state, SendState::Preparing);
    a.cancel(&listed.id).await.unwrap();
    assert!(!sending.is_finished(), "it was still sealing");
    assert_eq!(sending.await.unwrap().unwrap(), listed.id);
    let home = relay.homes.path().join("a");
    eventually(|| spools(&home) == 0).await;
    let state = state_of(&a, &listed.id);
    assert!(matches!(state, SendState::Cancelled(_)), "{state:?}");
    assert!(!relay.homes.path().join("b/inbox/big").exists());
    a.stop().await;
    b.stop().await;
}

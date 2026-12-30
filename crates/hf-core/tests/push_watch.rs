//! A send from a phone to a device that is off leaves a watch (wire §8.7), and `send_now`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "push_watch/relay.rs"]
mod relay;

use std::fs;
use std::time::{Duration, Instant};

use common::{CHILD, WAITING, delivered, run_child, send, state_of, until};
use hf_core::api::{Core, FileSource, PushShown};
use hf_core::state::{PairKind, Store};
use relay::{Setup, store, waits};

/// Whether this is the child that runs the test; if not, runs it in one.
fn in_child(name: &str) -> bool {
    if std::env::var_os(CHILD).is_some() {
        return true;
    }
    run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    false
}

/// Whether the service runs: a send without it is refused saying so.
async fn running(core: &Core) -> bool {
    let refused = core.send_files("nobody", vec![]).await.unwrap_err();
    !refused.to_string().contains("start the service")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_queued_send_on_a_phone_posts_one_watch() {
    if !in_child("a_queued_send_on_a_phone_posts_one_watch") {
        return;
    }
    let mut t = Setup::new(true, 16384).await;
    let (first, _) = send(&t.relay, &t.a, "one").await;
    let (second, _) = send(&t.relay, &t.a, "two").await;
    until(&t.a, &first, |s| *s == WAITING).await;
    until(&t.a, &second, |s| *s == WAITING).await;
    waits("a watch", || t.watches() == 1).await;
    let token = store(&t.home("a")).devices[0].watch_token.clone().unwrap();
    assert!(!format!("{:?}", store(&t.home("a"))).contains(&*store(&t.home("a")).self_token));

    // The relay forgets its watches; the phone posts them again at its next start, with the same token.
    t.a.stop().await;
    t.restart_relay();
    assert_eq!(t.watches(), 0);
    t.a.start().await;
    waits("the watch again", || t.watches() == 1).await;
    let kept = store(&t.home("a")).devices[0].watch_token.clone().unwrap();
    assert!(kept == token);
    assert_eq!(t.watches(), 1);
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_restarts_gets_the_watch_again() {
    if !in_child("a_relay_that_restarts_gets_the_watch_again") {
        return;
    }
    let mut t = Setup::new(true, 16384).await;
    let (id, _) = send(&t.relay, &t.a, "one").await;
    until(&t.a, &id, |s| *s == WAITING).await;
    waits("a watch", || t.watches() == 1).await;
    // The phone goes on running, with nothing new to say.
    t.restart_relay();
    assert_eq!(t.watches(), 0);
    waits("the watch again", || t.watches() == 1).await;
    // It is the one that wakes this phone.
    t.b.start().await;
    t.wake().await;
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_is_watched_only_once_accepted() {
    if !in_child("a_person_is_watched_only_once_accepted") {
        return;
    }
    let t = Setup::new(true, 16384).await;
    t.a.stop().await;
    let person = |accepted| {
        let home = common::people::store(&t.home("a"));
        let mut state = home.load().unwrap();
        state.devices[0].kind = PairKind::Person;
        state.devices[0].accepted = accepted;
        home.save(&state).unwrap();
    };
    person(false);
    t.a.start().await;
    let (first, _) = send(&t.relay, &t.a, "one").await;
    until(&t.a, &first, |s| *s == WAITING).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(t.watches(), 0);
    t.a.stop().await;
    person(true);
    t.a.start().await;
    waits("a watch", || t.watches() == 1).await;
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_watch_fires_when_the_peer_connects_and_the_send_goes_out() {
    if !in_child("the_watch_fires_when_the_peer_connects_and_the_send_goes_out") {
        return;
    }
    let mut t = Setup::new(true, 16384).await;
    let (first, _) = send(&t.relay, &t.a, "one").await;
    until(&t.a, &first, |s| *s == WAITING).await;
    // A later second, so that its deadline is the latest.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let paths = ["x", "y"].map(|name| t.relay.homes.path().join(name));
    for path in &paths {
        fs::write(path, "two").unwrap();
    }
    let files = paths.map(FileSource::Path).into();
    let second = t.a.send_files("b", files).await.unwrap();
    until(&t.a, &second, |s| *s == WAITING).await;
    t.a.stop().await;
    // Posted to a relay that knows no watch, with both waiting: the one of the latest is named.
    t.restart_relay();
    t.a.start().await;
    waits("the watch", || t.watches() == 1).await;
    t.a.stop().await;

    t.b.start().await;
    let notice = t.wake().await;
    let before = fs::read(t.home("a").join("history.sealed")).unwrap();
    let state = fs::read(t.home("a").join("state.sealed")).unwrap();
    let shown = t.a.on_push(&notice).await;
    let expected = PushShown::Notice {
        from: "b".into(),
        count: 2,
        bytes: 6,
        fetch: false,
        tap: false,
        mine: true,
        photos: false,
    };
    assert_eq!(shown, expected);
    assert_eq!(
        fs::read(t.home("a").join("history.sealed")).unwrap(),
        before
    );
    assert_eq!(fs::read(t.home("a").join("state.sealed")).unwrap(), state);

    assert_eq!(t.a.send_now(60).await, 2);
    assert!(delivered(&state_of(&t.a, &first)));
    assert!(delivered(&state_of(&t.a, &second)));
    assert!(!running(&t.a).await);
    assert_eq!(t.a.on_push(&notice).await, PushShown::Fixed);
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn when_the_named_send_is_cancelled_the_other_is_posted() {
    if !in_child("when_the_named_send_is_cancelled_the_other_is_posted") {
        return;
    }
    let mut t = Setup::new(true, 16384).await;
    let (first, _) = send(&t.relay, &t.a, "one").await;
    until(&t.a, &first, |s| *s == WAITING).await;
    // A later second, so that its deadline is the latest.
    tokio::time::sleep(Duration::from_millis(1100)).await;
    let paths = ["x", "y"].map(|name| t.relay.homes.path().join(name));
    for path in &paths {
        fs::write(path, "two").unwrap();
    }
    let files = paths.map(FileSource::Path).into();
    let second = t.a.send_files("b", files).await.unwrap();
    until(&t.a, &second, |s| *s == WAITING).await;
    t.a.stop().await;
    t.restart_relay();
    t.a.start().await;
    waits("the watch of the later send", || t.watches() == 1).await;
    let token = store(&t.home("a")).devices[0].watch_token.clone().unwrap();

    // A relay that knows no watch: the next one it gets is the one the cancel brings.
    t.restart_relay();
    assert_eq!(t.watches(), 0);
    t.a.cancel(&second).await.unwrap();
    waits("the watch of the other send", || t.watches() == 1).await;
    assert!(store(&t.home("a")).devices[0].watch_token == Some(token));
    t.a.stop().await;
    t.b.start().await;
    let notice = t.wake().await;
    let shown = t.a.on_push(&notice).await;
    let expected = PushShown::Notice {
        from: "b".into(),
        count: 1,
        bytes: 3,
        fetch: false,
        tap: false,
        mine: true,
        photos: false,
    };
    assert_eq!(shown, expected);
    assert_eq!(t.watches(), 0);
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_desktop_posts_no_watch() {
    if !in_child("a_desktop_posts_no_watch") {
        return;
    }
    let t = Setup::new(false, 16384).await;
    let (id, _) = send(&t.relay, &t.a, "one").await;
    until(&t.a, &id, |s| *s == WAITING).await;
    // Nothing to wait for: past the second a phone takes to post.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(t.watches(), 0);
    let state = store(&t.home("a"));
    assert!(state.self_token.is_empty() && state.devices[0].watch_token.is_none());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_that_refuses_the_watch_does_not_disturb_the_send() {
    if !in_child("a_relay_that_refuses_the_watch_does_not_disturb_the_send") {
        return;
    }
    let t = Setup::new(true, 0).await;
    let (id, _) = send(&t.relay, &t.a, "one").await;
    until(&t.a, &id, |s| *s == WAITING).await;
    t.b.start().await;
    until(&t.a, &id, delivered).await;
    assert_eq!(t.watches(), 0);
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn send_now_leaves_a_running_service_running() {
    if !in_child("send_now_leaves_a_running_service_running") {
        return;
    }
    let t = Setup::new(true, 16384).await;
    assert_eq!(t.a.send_now(0).await, 0);
    let started = Instant::now();
    assert_eq!(t.a.send_now(1).await, 0);
    assert!(started.elapsed() >= Duration::from_secs(1));
    assert!(running(&t.a).await);
    t.a.stop().await;
    // With the peer off it ends by itself, long before its seconds.
    let started = Instant::now();
    assert_eq!(t.a.send_now(120).await, 0);
    assert!(started.elapsed() < Duration::from_mins(1));
    assert!(!running(&t.a).await);
}

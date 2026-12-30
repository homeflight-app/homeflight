//! FCM OAuth pause: pushes fail at once for a few seconds after a failed or cancelled fetch.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use hf_proto::push::PushOutcome;
use hf_push::limits::PER_RELATION;
use support::*;

#[tokio::test]
async fn a_failed_token_fetch_pauses_two_pushes_to_different_tokens() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.token_status.lock().unwrap() = 500;
    assert_eq!(
        post(&url, &good(2, "tok-a")).await,
        PushOutcome::ProviderError
    );
    assert_eq!(
        post(&url, &good(2, "tok-b")).await,
        PushOutcome::ProviderError
    );
    assert_eq!(fake.count("/token"), 1, "the second push is paused");
    assert!(fake.pushes().is_empty());
}

#[tokio::test]
async fn a_hanging_token_fetch_is_cancelled_and_answered_under_five_seconds() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.token_delay.lock().unwrap() = 30_000;
    let a = good(2, "hang-a");
    let b = good(2, "hang-b");
    let c = good(2, "hang-c");
    let started = Instant::now();
    let (oa, ob, oc) = tokio::join!(post(&url, &a), post(&url, &b), post(&url, &c));
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(5), "answered in {elapsed:?}");
    assert_eq!(
        (oa, ob, oc),
        (
            PushOutcome::ProviderError,
            PushOutcome::ProviderError,
            PushOutcome::ProviderError
        )
    );
    assert_eq!(fake.count("/token"), 1, "one fetch for three pushes");
    assert!(fake.pushes().is_empty());
}

#[tokio::test]
async fn pushes_during_a_running_fetch_wait_for_it() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.token_delay.lock().unwrap() = 300;
    let sends: Vec<_> = (0..5)
        .map(|i| {
            let url = url.clone();
            let req = good(2, &format!("wait-{i}"));
            tokio::spawn(async move { post(&url, &req).await })
        })
        .collect();
    for send in sends {
        assert_eq!(send.await.unwrap(), PushOutcome::Sent);
    }
    assert_eq!(fake.count("/token"), 1, "one fetch for five pushes");
    assert_eq!(fake.pushes().len(), 5);
}

#[tokio::test]
async fn pushes_after_a_failed_fetch_are_refused_for_the_pause() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.token_delay.lock().unwrap() = 200;
    *fake.token_status.lock().unwrap() = 500;
    let a = good(2, "fail-a");
    let b = good(2, "fail-b");
    let (oa, ob) = tokio::join!(post(&url, &a), post(&url, &b));
    assert_eq!(
        (oa, ob),
        (PushOutcome::ProviderError, PushOutcome::ProviderError)
    );
    assert_eq!(fake.count("/token"), 1, "one failed fetch");
    assert_eq!(
        post(&url, &good(2, "fail-c")).await,
        PushOutcome::ProviderError
    );
    assert_eq!(
        fake.count("/token"),
        1,
        "the pause refuses without fetching"
    );
    assert!(fake.pushes().is_empty());
}

#[tokio::test]
async fn a_push_never_sent_does_not_count() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.token_status.lock().unwrap() = 500;
    let req = good(2, "never");
    let t = now();
    for i in 0..6 {
        assert_eq!(s.handle(&req, t + i).await, PushOutcome::ProviderError);
    }
    assert_eq!(fake.count("/token"), 1);
    assert_eq!(
        s.handle(&req, t + 10).await,
        PushOutcome::ProviderError,
        "the places were given back"
    );
    assert_eq!(fake.count("/token"), 1);
    assert!(fake.pushes().is_empty());
}

#[tokio::test]
async fn six_pushes_behind_a_hanging_fetch_use_no_place_and_no_back_off() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.token_delay.lock().unwrap() = 30_000;
    let req = good(2, "same-token");
    let started = Instant::now();
    let sends: Vec<_> = (0..6)
        .map(|_| {
            let url = url.clone();
            let req = req.clone();
            tokio::spawn(async move { post(&url, &req).await })
        })
        .collect();
    for send in sends {
        assert_eq!(send.await.unwrap(), PushOutcome::ProviderError);
    }
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(fake.count("/token"), 1, "one fetch for six pushes");
    assert!(fake.pushes().is_empty());
    *fake.token_delay.lock().unwrap() = 0;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    for _ in 0..PER_RELATION {
        let sent = post(&url, &req).await;
        assert_eq!(sent, PushOutcome::Sent, "no place or back-off used");
    }
    assert_eq!(fake.pushes().len(), PER_RELATION);
}

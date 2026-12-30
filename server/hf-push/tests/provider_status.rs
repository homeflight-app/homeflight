//! Provider HTTP status handling (§11.3 rule 2): an accepted push and a rejected token keep their slots, the
//! second with back-off; any other failure gives them back with back-off, and an unavailable push without.
//! An APNs 403 on a fresh token does not renew the JWT.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use hf_proto::push::{PushOutcome, PushRequest};
use hf_push::Service;
use hf_push::limits::PER_RELATION;
use support::*;

/// Leaves six places of the hour, has the provider reject `req` six times as `fake` is set to, stepping
/// past each growing back-off, then checks that the hour is full.
async fn rejects_six_and_the_hour_is_full(s: &Service, req: &PushRequest, fake: &Fake) {
    let mut t = now();
    let status = std::mem::replace(&mut *fake.status.lock().unwrap(), 200);
    for _ in 0..PER_RELATION - 6 {
        assert_eq!(s.handle(req, t).await, PushOutcome::Sent);
    }
    *fake.status.lock().unwrap() = status;
    let mut wait = 0u64;
    for _ in 0..6 {
        assert_eq!(s.handle(req, t).await, PushOutcome::ProviderError);
        wait = if wait == 0 { 10 } else { wait * 2 };
        let early = s.handle(req, t + wait - 1).await;
        assert_eq!(early, PushOutcome::ProviderError, "still in back-off");
        t += wait;
    }
    assert_eq!(fake.pushes().len(), PER_RELATION);
    *fake.status.lock().unwrap() = 200;
    assert_eq!(
        s.handle(req, t).await,
        PushOutcome::RateLimited,
        "the rejections kept their slots"
    );
    assert_eq!(fake.pushes().len(), PER_RELATION);
}

#[tokio::test]
async fn a_rejected_push_counts() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.status.lock().unwrap() = 400;
    rejects_six_and_the_hour_is_full(&s, &good(1, "a400"), &fake).await;
}

#[tokio::test]
async fn apns_410_keeps_the_slot() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.status.lock().unwrap() = 410;
    rejects_six_and_the_hour_is_full(&s, &good(1, "a410"), &fake).await;
}

#[tokio::test]
async fn fcm_404_keeps_the_slot() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.status.lock().unwrap() = 404;
    rejects_six_and_the_hour_is_full(&s, &good(2, "f404"), &fake).await;
}

/// Fails `req` twice, stepping past the back-offs, then checks the pushes of an hour still fit.
async fn failures_twice_then_all_fit(s: &Service, req: &PushRequest, fake: &Fake) {
    let mut t = now();
    for wait in [0, 10] {
        t += wait;
        assert_eq!(s.handle(req, t).await, PushOutcome::ProviderError);
    }
    *fake.status.lock().unwrap() = 200;
    let t = t + 20;
    for i in 0..PER_RELATION as u64 {
        assert_eq!(s.handle(req, t + i).await, PushOutcome::Sent, "push {i}");
    }
    assert_eq!(
        s.handle(req, t + PER_RELATION as u64).await,
        PushOutcome::RateLimited,
        "the failures did not count"
    );
    assert_eq!(fake.pushes().len(), PER_RELATION + 2);
}

#[tokio::test]
async fn apns_503_gives_the_slot_back() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.status.lock().unwrap() = 503;
    failures_twice_then_all_fit(&s, &good(1, "a503"), &fake).await;
}

#[tokio::test]
async fn fcm_503_gives_the_slot_back() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.status.lock().unwrap() = 503;
    failures_twice_then_all_fit(&s, &good(2, "f503"), &fake).await;
}

#[tokio::test]
async fn apns_403_on_a_fresh_token_does_not_renew_the_jwt() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.status.lock().unwrap() = 403;
    assert_eq!(post(&url, &good(1, "e1")).await, PushOutcome::ProviderError);
    *fake.status.lock().unwrap() = 200;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    assert_eq!(post(&url, &good(1, "e2")).await, PushOutcome::Sent);
    let pushes = fake.pushes();
    assert_eq!(pushes.len(), 2);
    assert_eq!(
        pushes[0].headers["authorization"], pushes[1].headers["authorization"],
        "the fresh JWT is kept across a 403"
    );
}

#[tokio::test]
async fn fcm_400_invalid_argument_naming_the_token_keeps_the_slot() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.status.lock().unwrap() = 400;
    *fake.fcm_body.lock().unwrap() = serde_json::json!({
        "error": {
            "code": 400,
            "message": "The registration token is not a valid FCM registration token",
            "status": "INVALID_ARGUMENT"
        }
    })
    .to_string();
    rejects_six_and_the_hour_is_full(&s, &good(2, "f400"), &fake).await;
}

#[tokio::test]
async fn fcm_400_that_does_not_name_the_token_gives_the_slot_back() {
    let bodies = [
        r#"{"error":{"code":400,"message":"Invalid JSON payload received","status":"INVALID_ARGUMENT"}}"#,
        r#"{"error":{"code":400,"message":"The token is not valid","status":"FAILED_PRECONDITION"}}"#,
        r#"{"error":{"code":400,"message":"The token is not valid"}}"#,
        "not json",
        "",
    ];
    for answer in bodies {
        let (fake, addr) = fake_provider().await;
        let s = service(addr, None);
        *fake.status.lock().unwrap() = 400;
        *fake.fcm_body.lock().unwrap() = answer.into();
        failures_twice_then_all_fit(&s, &good(2, "f400bad"), &fake).await;
    }
}

#[tokio::test]
async fn a_push_cut_by_the_deadline_after_it_reached_the_provider_stays_counted() {
    let (fake, addr) = fake_provider().await;
    let s = service(addr, None);
    *fake.delay.lock().unwrap() = 8000;
    let req = good(2, "cut");
    let t = now();
    assert_eq!(s.handle(&req, t).await, PushOutcome::ProviderError);
    *fake.delay.lock().unwrap() = 0;
    let all = PER_RELATION as u64;
    for i in 1..all {
        assert_eq!(s.handle(&req, t + i).await, PushOutcome::Sent, "push {i}");
    }
    assert_eq!(s.handle(&req, t + all).await, PushOutcome::RateLimited);
}

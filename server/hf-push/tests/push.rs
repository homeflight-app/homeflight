//! hf-push against fake APNs and FCM servers (wire.md §11.3).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use hf_proto::pairing::base64url;
use hf_proto::push::{PushOutcome, WakeScope};
use hf_push::limits::{PER_RELATION, PER_TOKEN};
use serde_json::{Value, json};
use support::*;

fn json_of(s: &Seen) -> Value {
    serde_json::from_slice(&s.body).unwrap()
}

#[tokio::test]
async fn apns_wake_sends_one_push_with_the_fixed_payload() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    let mut req = good(1, "ab12cd");
    assert_eq!(post(&url, &req).await, PushOutcome::Sent);
    req.notice = Some(vec![7; 40]);
    assert_eq!(post(&url, &req).await, PushOutcome::Sent);
    let pushes = fake.pushes();
    assert_eq!(pushes.len(), 2);
    let first = &pushes[0];
    assert_eq!(first.path, "/3/device/ab12cd");
    assert_eq!(first.headers["apns-push-type"], "alert");
    assert_eq!(first.headers["apns-topic"], "app.topic");
    assert_eq!(first.headers["apns-priority"], "10");
    let bearer = first.headers["authorization"].to_str().unwrap();
    assert_eq!(
        bearer.strip_prefix("Bearer ").unwrap().split('.').count(),
        3
    );
    let fixed = json!({"aps": {"alert": {"loc-key": "HF_WAKE"}, "mutable-content": 1,
        "sound": "arrival.wav"}});
    assert_eq!(json_of(first), fixed);
    let mut with_notice = fixed;
    with_notice["hf"] = json!(base64url(&[7; 40]));
    assert_eq!(json_of(&pushes[1]), with_notice);
}

#[tokio::test]
async fn a_watch_that_fired_has_no_sound() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    let token = body(1, "ab12cd", WakeScope::SelfToken, now(), now() + 3600);
    let watch = request(&[2], &token, None);
    assert_eq!(post(&url, &watch).await, PushOutcome::Sent);
    let silent = json!({"aps": {"alert": {"loc-key": "HF_WAKE"}, "mutable-content": 1}});
    assert_eq!(json_of(&fake.pushes()[0]), silent);
}

#[tokio::test]
async fn fcm_wake_sends_one_push_and_reuses_the_access_token() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    assert_eq!(post(&url, &good(2, "fcm-token")).await, PushOutcome::Sent);
    let mut with_notice = good(2, "fcm-token");
    with_notice.notice = Some(vec![9; 10]);
    assert_eq!(post(&url, &with_notice).await, PushOutcome::Sent);
    let pushes = fake.pushes();
    assert_eq!(pushes.len(), 2);
    assert_eq!(pushes[0].path, "/v1/projects/proj-1");
    assert_eq!(pushes[0].headers["authorization"], "Bearer fake-access-1");
    let message = |hf: &str| json!({"message": {"token": "fcm-token", "android": {"priority": "HIGH"}, "data": {"hf": hf}}});
    assert_eq!(json_of(&pushes[0]), message(""));
    assert_eq!(json_of(&pushes[1]), message(&base64url(&[9; 10])));
    assert_eq!(fake.count("/token"), 1, "the OAuth token is cached");
}

#[tokio::test]
async fn refusals_give_their_outcome_and_no_push() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    let t = now();
    let expired = body(1, "aa", relation(1, 1), t - 7200, t - 100);
    assert_eq!(
        post(&url, &request(&[2], &expired, Some([1; 16]))).await,
        PushOutcome::Expired
    );
    let live = body(1, "aa", relation(1, 1), t, t + 3600);
    assert_eq!(
        post(&url, &request(&[2], &live, None)).await,
        PushOutcome::WrongUse
    );
    assert_eq!(
        post(&url, &request(&[2], &live, Some([9; 16]))).await,
        PushOutcome::WrongUse
    );
    let own = body(1, "aa", WakeScope::SelfToken, t, t + 3600);
    assert_eq!(
        post(&url, &request(&[2], &own, Some([1; 16]))).await,
        PushOutcome::WrongUse
    );
    let future = body(1, "aa", relation(1, 1), t + 3600, t + 7200);
    assert_eq!(
        post(&url, &request(&[2], &future, Some([1; 16]))).await,
        PushOutcome::WrongUse
    );
    let mut wrong_id = good(1, "aa");
    wrong_id.token.key_id = 1;
    assert_eq!(post(&url, &wrong_id).await, PushOutcome::Undecryptable);
    let mut unknown_id = good(1, "aa");
    unknown_id.token.key_id = 3;
    assert_eq!(post(&url, &unknown_id).await, PushOutcome::Undecryptable);
    let mut garbage = good(1, "aa");
    garbage.token.sealed = vec![0; 80];
    assert_eq!(post(&url, &garbage).await, PushOutcome::Undecryptable);
    assert!(fake.pushes().is_empty());
}

#[tokio::test]
async fn a_replayed_token_and_a_push_token_each_have_their_limit() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    let req = good(1, "bb");
    for _ in 0..PER_RELATION {
        assert_eq!(post(&url, &req).await, PushOutcome::Sent);
    }
    assert_eq!(post(&url, &req).await, PushOutcome::RateLimited);
    assert_eq!(fake.pushes().len(), PER_RELATION);
    for relation_id in (2..).take(PER_TOKEN - PER_RELATION) {
        let b = body(1, "bb", relation(1, relation_id), now(), now() + 3600);
        assert_eq!(
            post(&url, &request(&[2], &b, Some([1; 16]))).await,
            PushOutcome::Sent
        );
    }
    let b = body(1, "bb", relation(1, 200), now(), now() + 3600);
    let over = request(&[2], &b, Some([1; 16]));
    assert_eq!(post(&url, &over).await, PushOutcome::RateLimited);
    assert_eq!(fake.pushes().len(), PER_TOKEN);
}

#[tokio::test]
async fn both_key_ids_work_while_a_key_rotates() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    let b = body(1, "cc", relation(1, 1), now(), now() + 3600);
    let old = request(&[1], &b, Some([1; 16]));
    let new = request(&[1, 2], &b, Some([1; 16]));
    assert_eq!((old.token.key_id, new.token.key_id), (1, 2));
    assert_eq!(post(&url, &old).await, PushOutcome::Sent);
    assert_eq!(post(&url, &new).await, PushOutcome::Sent);
    assert_eq!(fake.pushes().len(), 2);
}

#[tokio::test]
async fn a_provider_failure_is_outcome_5_and_a_bad_body_is_400() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.status.lock().unwrap() = 410;
    assert_eq!(post(&url, &good(1, "dd")).await, PushOutcome::ProviderError);
    assert_eq!(post(&url, &good(2, "dd")).await, PushOutcome::ProviderError);
    let bad = reqwest::Client::new()
        .post(&url)
        .body(vec![0xff; 20])
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status(), 400);
    let mut unsafe_token = good(1, "../../x");
    unsafe_token.notice = None;
    assert_eq!(post(&url, &unsafe_token).await, PushOutcome::ProviderError);
}

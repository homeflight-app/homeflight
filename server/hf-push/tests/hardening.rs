//! What a hostile caller may try: tokens written another way, topics that are not ours, replayed requests,
//! failures that use up a limit and slow providers. Memory is in `flood_memory`, logs in `logs`.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::time::{Duration, Instant};

use hf_proto::push::PushOutcome;
use hf_push::auth::{Auth, mac};
use hf_push::limits::PER_RELATION;
use support::*;

#[tokio::test]
async fn case_variants_of_an_apns_token_share_one_limit_and_bad_hex_is_refused() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    let spellings = [
        "abcdef01", "ABCDEF01", "AbCdEf01", "aBcDeF01", "ABCdef01", "abcDEF01",
    ];
    for s in spellings.into_iter().cycle().take(PER_RELATION) {
        assert_eq!(post(&url, &good(1, s)).await, PushOutcome::Sent);
    }
    assert_eq!(
        post(&url, &good(1, "abcDef01")).await,
        PushOutcome::RateLimited
    );
    let pushes = fake.pushes();
    assert_eq!(pushes.len(), PER_RELATION);
    assert!(
        pushes.iter().all(|p| p.path == "/3/device/abcdef01"),
        "sent in lower case"
    );
    for bad in ["abc", "abcdeg01", "ab cd"] {
        assert_eq!(post(&url, &good(1, bad)).await, PushOutcome::ProviderError);
    }
    assert_eq!(fake.pushes().len(), PER_RELATION);
}

#[tokio::test]
async fn a_topic_or_project_that_is_not_ours_is_refused_without_a_request() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    let t = now();
    let mut apns = body(1, "aa11", relation(1, 1), t, t + 3600);
    apns.topic = "com.other.app.voip".into();
    let mut fcm = body(2, "tok", relation(1, 1), t, t + 3600);
    fcm.topic = "someone-elses-project".into();
    for b in [apns, fcm] {
        let req = request(&[2], &b, Some([1; 16]));
        assert_eq!(post(&url, &req).await, PushOutcome::ProviderError);
    }
    assert!(fake.seen.lock().unwrap().is_empty(), "no request at all");
}

async fn raw(url: &str, auth: Option<String>, body: Vec<u8>) -> u16 {
    let mut r = reqwest::Client::new().post(url).body(body);
    if let Some(a) = auth {
        r = r.header("hf-push-auth", a);
    }
    r.send().await.unwrap().status().as_u16()
}

#[tokio::test]
async fn push_needs_a_fresh_mac_of_the_relay_secret_and_each_is_used_once() {
    let (_fake, addr) = fake_provider().await;
    let auth = Auth::from_hex(RELAY_SECRET, 100).unwrap();
    let url = start_service(service(addr, Some(auth))).await;
    let body = good(1, "ab12").encode();
    let key = *blake3::Hash::from_hex(RELAY_SECRET).unwrap().as_bytes();
    let header = |t: u64, b: &[u8]| format!("{t} {}", mac(&key, "POST", "/push", t, b).to_hex());
    let t = now();
    assert_eq!(raw(&url, None, body.clone()).await, 401, "unsigned");
    assert_eq!(
        raw(&url, Some(header(t - 90, &body)), body.clone()).await,
        401,
        "stale"
    );
    assert_eq!(
        raw(&url, Some(header(t, b"other")), body.clone()).await,
        401,
        "other body"
    );
    let fresh = header(t, &body);
    assert_eq!(raw(&url, Some(fresh.clone()), body.clone()).await, 200);
    assert_eq!(raw(&url, Some(fresh), body).await, 401, "replayed");
}

#[tokio::test]
async fn the_relay_client_signs_and_hf_push_accepts_only_with_the_shared_secret() {
    let (fake, addr) = fake_provider().await;
    let auth = Auth::from_hex(RELAY_SECRET, 100).unwrap();
    let url = start_service(service(addr, Some(auth))).await;
    let mut relay = hf_relay::config::Config {
        push_url: Some(url),
        ..hf_relay::config::Config::default()
    };
    let req = good(1, "ab12");
    assert!(
        hf_relay::push::push(&relay, &req).await.is_err(),
        "no secret"
    );
    relay.push_secret = hf_relay::push::Secret::from_hex(&"02".repeat(32));
    assert!(
        hf_relay::push::push(&relay, &req).await.is_err(),
        "wrong secret"
    );
    relay.push_secret = hf_relay::push::Secret::from_hex(RELAY_SECRET);
    let outcome = hf_relay::push::push(&relay, &req).await;
    assert!(matches!(outcome, Ok(PushOutcome::Sent)), "{outcome:?}");
    assert_eq!(fake.pushes().len(), 1);
}

#[tokio::test]
async fn failed_pushes_do_not_use_up_the_limit_and_back_off() {
    let (fake, addr) = fake_provider().await;
    let service = service(addr, None);
    let req = good(1, "cc01");
    let t = now();
    *fake.status.lock().unwrap() = 503;
    assert_eq!(service.handle(&req, t).await, PushOutcome::ProviderError);
    assert_eq!(
        service.handle(&req, t + 1).await,
        PushOutcome::ProviderError
    );
    assert_eq!(
        fake.pushes().len(),
        1,
        "back-off: no second request within 10 s"
    );
    assert_eq!(
        service.handle(&req, t + 11).await,
        PushOutcome::ProviderError
    );
    *fake.status.lock().unwrap() = 200;
    let all = PER_RELATION as u64;
    for i in 0..all {
        assert_eq!(service.handle(&req, t + 40 + i).await, PushOutcome::Sent);
    }
    assert_eq!(
        service.handle(&req, t + 40 + all).await,
        PushOutcome::RateLimited
    );
    assert_eq!(fake.pushes().len(), PER_RELATION + 2);
}

#[tokio::test]
async fn hf_push_answers_within_its_deadline_which_is_below_the_relays() {
    assert!(hf_push::DEADLINE < hf_relay::push::WAIT);
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.delay.lock().unwrap() = 8000;
    let started = Instant::now();
    assert_eq!(
        post(&url, &good(1, "dd01")).await,
        PushOutcome::ProviderError
    );
    let took = started.elapsed();
    assert!(
        took < hf_push::DEADLINE + Duration::from_millis(500),
        "{took:?}"
    );
}

#[tokio::test]
async fn an_fcm_access_token_refused_with_401_is_fetched_again() {
    let (fake, addr) = fake_provider().await;
    let url = start(addr).await;
    *fake.status.lock().unwrap() = 401;
    assert_eq!(post(&url, &good(2, "f1")).await, PushOutcome::ProviderError);
    *fake.status.lock().unwrap() = 200;
    let mut other = good(2, "f2");
    other.notice = None;
    assert_eq!(post(&url, &other).await, PushOutcome::Sent);
    assert_eq!(fake.count("/token"), 2, "a new token after the 401");
    let last = fake.pushes().pop().unwrap();
    assert_eq!(last.headers["authorization"], "Bearer fake-access-2");
}

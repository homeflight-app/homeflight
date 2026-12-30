//! Fake APNs and FCM servers, a running hf-push, and a token minter.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used)]

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post as route;
use hf_crypto::keys::{PushSigningKey, Signer};
use hf_crypto::push::{PushSecret, seal_wake_token};
use hf_crypto::verify::push_keys;
use hf_proto::common::{Ext, Id16};
use hf_proto::push::{
    PushKey, PushKeys, PushOutcome, PushRequest, PushResult, WakeBody, WakeScope,
};
use hf_push::apns::Apns;
use hf_push::auth::Auth;
use hf_push::fcm::Fcm;
use hf_push::provider::{Providers, client};
use hf_push::{Service, serve};
use tokio::net::TcpListener;

mod keys;
mod tls;

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// What a fake provider saw.
#[derive(Debug, Clone)]
pub struct Seen {
    pub path: String,
    pub headers: HeaderMap,
    pub body: Bytes,
}

#[derive(Clone, Default)]
pub struct Fake {
    pub seen: Arc<Mutex<Vec<Seen>>>,
    pub status: Arc<Mutex<u16>>,
    /// Milliseconds a push waits before it is answered.
    pub delay: Arc<Mutex<u64>>,
    pub token_status: Arc<Mutex<u16>>,
    /// Milliseconds the token endpoint waits before it is answered.
    pub token_delay: Arc<Mutex<u64>>,
    /// The body the FCM endpoint answers with.
    pub fcm_body: Arc<Mutex<String>>,
}

impl Fake {
    pub fn pushes(&self) -> Vec<Seen> {
        let all = self.seen.lock().unwrap().clone();
        all.into_iter().filter(|s| s.path != "/token").collect()
    }

    pub fn count(&self, path: &str) -> usize {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|s| s.path == path)
            .count()
    }
}

fn record(fake: &Fake, path: String, headers: HeaderMap, body: Bytes) -> StatusCode {
    fake.seen.lock().unwrap().push(Seen {
        path,
        headers,
        body,
    });
    StatusCode::from_u16(*fake.status.lock().unwrap()).unwrap()
}

async fn delay(f: &Fake) {
    let ms = *f.delay.lock().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
}

async fn apns(
    State(f): State<Fake>,
    Path(token): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> StatusCode {
    delay(&f).await;
    record(&f, format!("/3/device/{token}"), headers, body)
}

async fn fcm(
    State(f): State<Fake>,
    Path(project): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, String) {
    delay(&f).await;
    let status = record(&f, format!("/v1/projects/{project}"), headers, body);
    let answer = f.fcm_body.lock().unwrap().clone();
    (status, answer)
}

/// The OAuth endpoint grants a new token each time, unless told to fail or wait.
async fn token(State(f): State<Fake>, headers: HeaderMap, body: Bytes) -> (StatusCode, String) {
    record(&f, "/token".into(), headers, body);
    let ms = *f.token_delay.lock().unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(ms)).await;
    let status = StatusCode::from_u16(*f.token_status.lock().unwrap()).unwrap();
    if !status.is_success() {
        return (status, String::new());
    }
    let n = f.count("/token");
    (
        StatusCode::OK,
        format!(r#"{{"access_token":"fake-access-{n}","expires_in":3600}}"#),
    )
}

pub async fn fake_provider() -> (Fake, SocketAddr) {
    let fake = Fake {
        status: Arc::new(Mutex::new(200)),
        token_status: Arc::new(Mutex::new(200)),
        ..Fake::default()
    };
    let app = Router::new()
        .route("/3/device/{token}", route(apns))
        .route("/v1/projects/{project}/messages:send", route(fcm))
        .route("/token", route(token))
        .with_state(fake.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await });
    (fake, addr)
}

fn service_account(token_uri: &str) -> Vec<u8> {
    serde_json::json!({
        "client_email": "push@example.iam", "private_key": keys::RSA_PEM, "token_uri": token_uri
    })
    .to_string()
    .into_bytes()
}

/// The secret shared with the relay in these tests.
pub const RELAY_SECRET: &str = "0101010101010101010101010101010101010101010101010101010101010101";

/// An hf-push service with keys 1 and 2, pointed at `fake` for both providers (topic `app.topic`, project
/// `proj-1`).
pub fn service(fake: SocketAddr, auth: Option<Auth>) -> Service {
    tls::install();
    let base = format!("http://{fake}");
    let apns = Apns::new(
        client(false).unwrap(),
        keys::EC_PEM.as_bytes(),
        ("KEYID".into(), "TEAMID".into()),
        vec!["app.topic".into()],
        (Some(base.clone()), Some(base.clone())),
    )
    .unwrap();
    let token_url = format!("{base}/token");
    let fcm = Fcm::new(
        client(false).unwrap(),
        &service_account(&token_url),
        "proj-1".into(),
        (Some(base), None),
    )
    .unwrap();
    let providers = Providers {
        apns: Some(apns),
        fcm: Some(fcm),
    };
    Service::new(vec![secret(1), secret(2)], providers, auth, 1000)
}

/// A running hf-push (see [`service`]) that takes unsigned requests; its URL.
pub async fn start(fake: SocketAddr) -> String {
    start_service(service(fake, None)).await
}

/// `service` listening on a local port; its URL.
pub async fn start_service(service: Service) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/push", listener.local_addr().unwrap());
    tokio::spawn(serve(listener, Arc::new(service), std::future::pending()));
    url
}

static SECRETS: OnceLock<Vec<String>> = OnceLock::new();

/// Wake-token key `id` (1 to 3), the same in every call of this process.
pub fn secret(id: u64) -> PushSecret {
    let all = SECRETS.get_or_init(|| {
        (0..4)
            .map(|i| PushSecret::generate(i).to_secret().to_string())
            .collect()
    });
    PushSecret::from_secret(id, &all[usize::try_from(id).unwrap()]).unwrap()
}

/// A verified key list holding the keys `ids`.
pub fn key_list(ids: &[u64]) -> hf_proto::common::Verified<PushKeys> {
    let signer = PushSigningKey::generate().unwrap();
    let keys = ids
        .iter()
        .map(|&key_id| PushKey {
            key_id,
            recipient: secret(key_id).recipient(),
            not_after: now() + 86_400 * 300,
            ext: Ext::default(),
        })
        .collect();
    let list = PushKeys {
        keys,
        issued: now(),
        ext: Ext::default(),
    };
    push_keys(signer.sign(list), &signer.public(), 0).unwrap()
}

pub fn body(service: u64, token: &str, scope: WakeScope, minted: u64, expires: u64) -> WakeBody {
    WakeBody {
        service,
        push_token: token.into(),
        topic: if service == 1 {
            "app.topic".into()
        } else {
            "proj-1".into()
        },
        environment: 1,
        expires,
        minted,
        scope,
        ext: Ext::default(),
    }
}

pub fn relation(mailbox: u8, relation: u8) -> WakeScope {
    WakeScope::Relation {
        mailbox: [mailbox; 16],
        relation: [relation; 16],
    }
}

/// A request whose token is `body` sealed to the newest of `ids`.
pub fn request(ids: &[u64], body: &WakeBody, mailbox: Option<Id16>) -> PushRequest {
    let token = seal_wake_token(&key_list(ids), body, now()).unwrap();
    PushRequest {
        token,
        notice: None,
        mailbox,
        ext: Ext::default(),
    }
}

/// A fresh relation token for `service`, valid one hour, for mailbox 1.
pub fn good(service: u64, token: &str) -> PushRequest {
    let b = body(service, token, relation(1, 1), now(), now() + 3600);
    request(&[2], &b, Some([1; 16]))
}

pub async fn post(url: &str, request: &PushRequest) -> PushOutcome {
    tls::install();
    let answer = reqwest::Client::new()
        .post(url)
        .body(request.encode())
        .send()
        .await
        .unwrap();
    assert_eq!(answer.status(), 200);
    PushResult::decode(&answer.bytes().await.unwrap())
        .unwrap()
        .outcome
}

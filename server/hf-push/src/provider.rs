//! The push providers (§11.3 rules 3 and 4). The payload is fixed: only the notice, which the relay
//! forwards as is and the app checks, comes from the request.

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use hf_proto::pairing::base64url;
use hf_proto::push::{WakeBody, WakeScope};
use reqwest::Client;
use serde_json::{Value, json};

use crate::apns::Apns;
use crate::fcm::Fcm;

/// The whole of one push, OAuth fetch included, ends within this; the relay waits 5 s (§11.3 rule 6).
pub const DEADLINE: Duration = Duration::from_secs(4);

/// The HTTP client both providers share: no redirects, no proxy, HTTPS only in production.
///
/// # Errors
/// When the TLS setup fails.
pub fn client(https_only: bool) -> Result<Client, String> {
    Client::builder()
        .timeout(DEADLINE.saturating_add(Duration::from_secs(1)))
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .https_only(https_only)
        .build()
        .map_err(|_| "cannot build the HTTP client".to_owned())
}

/// What the provider answered to one push (§11.3 rule 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// The provider took the push: counted.
    Sent,
    /// The provider rejected the token (APNs 400/410; FCM 404, or 400 with an error body whose `status`
    /// is `INVALID_ARGUMENT` and that names the token): counted, with back-off.
    Rejected,
    /// No credential could be had, so no request reached the provider: given back, no back-off.
    Unavailable,
    /// Any other failure: given back, with back-off.
    Failed,
}

/// The configured providers.
#[derive(Default)]
pub struct Providers {
    /// Service 1.
    pub apns: Option<Apns>,
    /// Service 2.
    pub fcm: Option<Fcm>,
}

/// The APNs body: a fixed localized alert and the notice. A wake for something sent (a relation
/// token) names the app's own sound; a watch that fired (a self token) is silent.
pub(crate) fn apns_payload(scope: &WakeScope, notice: Option<&[u8]>) -> Value {
    let mut payload = json!({"aps": {"alert": {"loc-key": "HF_WAKE"}, "mutable-content": 1}});
    if matches!(scope, WakeScope::Relation { .. }) {
        payload["aps"]["sound"] = json!("arrival.wav");
    }
    if let (Some(n), Some(map)) = (notice, payload.as_object_mut()) {
        map.insert("hf".into(), Value::String(base64url(n)));
    }
    payload
}

/// The FCM body: data only, the app shows its own text.
pub(crate) fn fcm_payload(token: &str, notice: Option<&[u8]>) -> Value {
    let hf = notice.map(base64url).unwrap_or_default();
    json!({"message": {"token": token, "android": {"priority": "HIGH"}, "data": {"hf": hf}}})
}

impl Providers {
    /// The canonical push token of `body` (the key of the rate limits), when its service is configured, its
    /// topic or project is ours and the token is well formed; otherwise outcome 5 before anything is counted.
    #[must_use]
    pub fn canonical(&self, body: &WakeBody) -> Option<Vec<u8>> {
        match body.service {
            1 => self.apns.as_ref()?.canonical(body),
            2 => self.fcm.as_ref()?.canonical(body),
            _ => None,
        }
    }

    /// Pushes to the canonical `token` of `body`; any failure is outcome 5, whose cause is not logged
    /// beyond a status code. `started` is set once the request to the provider begins.
    pub async fn send(
        &self,
        body: &WakeBody,
        token: &[u8],
        notice: Option<&[u8]>,
        started: &AtomicBool,
    ) -> Outcome {
        match (body.service, &self.apns, &self.fcm) {
            (1, Some(a), _) => a.send(body, token, notice, started).await,
            (2, _, Some(f)) => f.send(token, notice, started).await,
            _ => Outcome::Failed,
        }
    }
}

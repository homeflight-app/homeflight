//! APNs over HTTP/2 with our own ES256 token (§11.3 rule 3).

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hf_proto::push::WakeBody;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::Client;
use serde::Serialize;
use tokio::sync::Mutex;

use crate::cache::Cached;
use crate::provider::{Outcome, apns_payload};

const PRODUCTION: &str = "https://api.push.apple.com";
const SANDBOX: &str = "https://api.sandbox.push.apple.com";
/// Apple wants a fresh token between 20 and 60 minutes old, and no new one more often than every 20 minutes.
const TOKEN_LIFE: Duration = Duration::from_mins(40);
const TOKEN_MIN_AGE: Duration = Duration::from_mins(20);
/// A device token is hex: at most 100 bytes (§11.3 rule 3).
const TOKEN_MAX: usize = 100;

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    iat: u64,
}

/// An APNs account.
pub struct Apns {
    client: Client,
    key: EncodingKey,
    key_id: String,
    team_id: String,
    topics: Vec<String>,
    production: String,
    sandbox: String,
    token: Mutex<Cached>,
}

impl Apns {
    /// An account from the `.p8` PEM for the apps `topics`; the URLs default to Apple's hosts.
    ///
    /// # Errors
    /// When the PEM is not an EC key.
    pub fn new(
        client: Client,
        pem: &[u8],
        (key_id, team_id): (String, String),
        topics: Vec<String>,
        urls: (Option<String>, Option<String>),
    ) -> Result<Self, String> {
        let key = EncodingKey::from_ec_pem(pem).map_err(|_| "the APNs key is not a P-256 PEM")?;
        Ok(Apns {
            client,
            key,
            key_id,
            team_id,
            topics,
            production: urls.0.unwrap_or_else(|| PRODUCTION.into()),
            sandbox: urls.1.unwrap_or_else(|| SANDBOX.into()),
            token: Mutex::new(Cached::default()),
        })
    }

    /// The canonical device token (its bytes; any hex case is the same token), when the topic is one of
    /// ours and the token is hex of 1 to 100 bytes.
    #[must_use]
    pub fn canonical(&self, body: &WakeBody) -> Option<Vec<u8>> {
        if !self.topics.contains(&body.topic) || body.push_token.len() > 2 * TOKEN_MAX {
            return None;
        }
        hex::decode(&body.push_token).ok().filter(|t| !t.is_empty())
    }

    async fn bearer(&self) -> Option<String> {
        let mut cached = self.token.lock().await;
        let at = Instant::now();
        if let Some(token) = cached.get(at) {
            return Some(token);
        }
        let mut header = Header::new(Algorithm::ES256);
        header.kid = Some(self.key_id.clone());
        let iat = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let claims = Claims {
            iss: &self.team_id,
            iat,
        };
        let token = jsonwebtoken::encode(&header, &claims, &self.key).ok()?;
        cached.put(token.clone(), at, TOKEN_LIFE);
        Some(token)
    }

    /// Sends the wake push to the canonical `token`; 400 and 410 mean the token is bad.
    pub async fn send(
        &self,
        body: &WakeBody,
        token: &[u8],
        notice: Option<&[u8]>,
        started: &AtomicBool,
    ) -> Outcome {
        let Some(bearer) = self.bearer().await else {
            return Outcome::Unavailable;
        };
        let host = if body.environment == 2 {
            &self.sandbox
        } else {
            &self.production
        };
        started.store(true, Ordering::Relaxed);
        let answer = self
            .client
            .post(format!("{host}/3/device/{}", hex::encode(token)))
            .bearer_auth(bearer)
            .header("apns-push-type", "alert")
            .header("apns-topic", &body.topic)
            .header("apns-priority", "10")
            .json(&apns_payload(&body.scope, notice))
            .send()
            .await;
        self.judge(answer).await
    }

    /// Maps the HTTP outcome: 400/410 reject the token, 401/403 pause the token cache, the rest fail.
    async fn judge(&self, answer: Result<reqwest::Response, reqwest::Error>) -> Outcome {
        let Ok(r) = answer else {
            tracing::warn!("apns unreachable");
            return Outcome::Failed;
        };
        if r.status().is_success() {
            return Outcome::Sent;
        }
        let status = r.status().as_u16();
        if matches!(status, 401 | 403) {
            self.token
                .lock()
                .await
                .refused(Instant::now(), TOKEN_MIN_AGE);
        }
        tracing::warn!(status, "apns refused");
        if matches!(status, 400 | 410) {
            Outcome::Rejected
        } else {
            Outcome::Failed
        }
    }
}

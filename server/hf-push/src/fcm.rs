//! FCM HTTP v1 with a service-account OAuth token (§11.3 rule 4).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex as StdMutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hf_proto::push::WakeBody;
use jsonwebtoken::{Algorithm, EncodingKey, Header};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Mutex, watch};

use crate::cache::Cached;
use crate::provider::{Outcome, fcm_payload};

const API: &str = "https://fcm.googleapis.com";
const SCOPE: &str = "https://www.googleapis.com/auth/firebase.messaging";
const GRANT: &str = "urn%3Aietf%3Aparams%3Aoauth%3Agrant-type%3Ajwt-bearer";
/// A registration token is opaque text of these characters, at most 4096 bytes (§11.3 rule 4).
const TOKEN_MAX: usize = 4096;
/// After a failed OAuth fetch, pushes fail at once for this long.
const FETCH_PAUSE: Duration = Duration::from_secs(5);

/// The fields of the service-account JSON that are used.
#[derive(Deserialize)]
pub struct ServiceAccount {
    client_email: String,
    private_key: String,
    token_uri: String,
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    scope: &'a str,
    aud: &'a str,
    iat: u64,
    exp: u64,
}

#[derive(Deserialize)]
struct Granted {
    access_token: String,
    expires_in: u64,
}

/// Whether a 400 error body says `INVALID_ARGUMENT` and names the token.
fn names_the_token(body: &[u8], token: &str) -> bool {
    let Ok(v) = serde_json::from_slice::<Value>(body) else {
        return false;
    };
    let Some(error) = v.get("error") else {
        return false;
    };
    if error.get("status").and_then(Value::as_str) != Some("INVALID_ARGUMENT") {
        return false;
    }
    let text = error.to_string();
    text.to_ascii_lowercase().contains("token") || text.contains(token)
}

/// What a refusal says about the token: 404, and a 400 that names it, reject it.
async fn refusal(status: u16, answer: reqwest::Response, token: &str) -> Outcome {
    let rejected = match status {
        404 => true,
        400 => names_the_token(&answer.bytes().await.unwrap_or_default(), token),
        _ => false,
    };
    if rejected {
        Outcome::Rejected
    } else {
        Outcome::Failed
    }
}

/// An FCM project's credentials.
pub struct Fcm {
    client: Client,
    key: EncodingKey,
    client_email: String,
    project: String,
    api: String,
    token_url: String,
    token: Mutex<Cached>,
    fetching: StdMutex<bool>,
    fetched: watch::Sender<u64>,
}

/// Clears the running-fetch flag and wakes the pushers waiting for it.
struct Leader<'a>(&'a Fcm);

impl Drop for Leader<'_> {
    fn drop(&mut self) {
        *self
            .0
            .fetching
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = false;
        self.0.fetched.send_modify(|n| *n = n.wrapping_add(1));
    }
}

impl Fcm {
    /// From the service-account JSON, for the FCM project `project`; the URLs default to Google's.
    ///
    /// # Errors
    /// When the JSON or its RSA key is malformed.
    pub fn new(
        client: Client,
        json: &[u8],
        project: String,
        (api, token_url): (Option<String>, Option<String>),
    ) -> Result<Self, String> {
        let account: ServiceAccount =
            serde_json::from_slice(json).map_err(|_| "the FCM service account is not valid")?;
        let key = EncodingKey::from_rsa_pem(account.private_key.as_bytes())
            .map_err(|_| "the FCM private key is not an RSA PEM")?;
        Ok(Fcm {
            client,
            key,
            client_email: account.client_email,
            project,
            api: api.unwrap_or_else(|| API.into()),
            token_url: token_url.unwrap_or(account.token_uri),
            token: Mutex::new(Cached::default()),
            fetching: StdMutex::new(false),
            fetched: watch::channel(0).0,
        })
    }

    /// The canonical registration token (its bytes, which are case-sensitive), when the project is ours and the
    /// token is 1 to 4096 characters of `A-Z a-z 0-9 - _ : .`.
    #[must_use]
    pub fn canonical(&self, body: &WakeBody) -> Option<Vec<u8>> {
        let t = body.push_token.as_bytes();
        let ok = body.topic == self.project
            && (1..=TOKEN_MAX).contains(&t.len())
            && t.iter()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b':' | b'.'));
        ok.then(|| t.to_vec())
    }

    async fn fetch(&self) -> Option<(String, Duration)> {
        let iat = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let claims = Claims {
            iss: &self.client_email,
            scope: SCOPE,
            aud: &self.token_url,
            iat,
            exp: iat.saturating_add(3600),
        };
        let jwt = jsonwebtoken::encode(&Header::new(Algorithm::RS256), &claims, &self.key).ok()?;
        let answer = self
            .client
            .post(&self.token_url)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(format!("grant_type={GRANT}&assertion={jwt}"))
            .send()
            .await
            .ok()?;
        let granted: Granted = answer.error_for_status().ok()?.json().await.ok()?;
        // At most an hour, renewed a minute early.
        let life = granted.expires_in.min(3600).saturating_sub(60);
        Some((granted.access_token, Duration::from_secs(life)))
    }

    async fn access_token(&self) -> Option<String> {
        let mut changes = self.fetched.subscribe();
        let at = Instant::now();
        {
            let cached = self.token.lock().await;
            if let Some(token) = cached.get(at) {
                return Some(token);
            }
            if cached.paused(at) {
                return None;
            }
        }
        let leader = {
            let mut fetching = self.fetching.lock().unwrap_or_else(PoisonError::into_inner);
            if *fetching {
                None
            } else {
                *fetching = true;
                Some(Leader(self))
            }
        };
        let Some(_leader) = leader else {
            let _ = changes.changed().await;
            return self.token.lock().await.get(Instant::now());
        };
        let at = Instant::now();
        {
            let cached = self.token.lock().await;
            if let Some(token) = cached.get(at) {
                return Some(token);
            }
            if cached.paused(at) {
                return None;
            }
        }
        let fetched = self.fetch().await;
        let mut cached = self.token.lock().await;
        if let Some((token, life)) = fetched {
            cached.put(token.clone(), Instant::now(), life);
            Some(token)
        } else {
            cached.failed(Instant::now(), FETCH_PAUSE);
            None
        }
    }

    /// Sends the wake push to the canonical `token`; 404 and a 400 that names the token as
    /// `INVALID_ARGUMENT` mean the token is bad.
    pub async fn send(&self, token: &[u8], notice: Option<&[u8]>, started: &AtomicBool) -> Outcome {
        let Some(bearer) = self.access_token().await else {
            tracing::warn!("fcm token not obtained");
            return Outcome::Unavailable;
        };
        let token = String::from_utf8_lossy(token);
        let url = format!("{}/v1/projects/{}/messages:send", self.api, self.project);
        started.store(true, Ordering::Relaxed);
        let answer = self
            .client
            .post(url)
            .bearer_auth(bearer)
            .json(&fcm_payload(&token, notice))
            .send()
            .await;
        self.judge(answer, &token).await
    }

    /// Maps the HTTP outcome: 404 and a 400 error body that names the token as `INVALID_ARGUMENT` reject
    /// it, 401/403 pause the token cache, the rest fail.
    async fn judge(
        &self,
        answer: Result<reqwest::Response, reqwest::Error>,
        token: &str,
    ) -> Outcome {
        let Ok(r) = answer else {
            tracing::warn!("fcm unreachable");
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
                .refused(Instant::now(), Duration::ZERO);
        }
        tracing::warn!(status, "fcm refused");
        refusal(status, r, token).await
    }
}

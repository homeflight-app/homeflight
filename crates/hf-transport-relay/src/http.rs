//! HTTP calls to the relay: owner and quota headers, error answers and the small requests.

use std::time::Duration;

use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::{ids, kdf};
use hf_proto::Error;
use hf_proto::common::Id16;
use hf_proto::limits::CAPABILITIES_MAX;
use hf_proto::relay::{
    Capabilities, QuotaStatusHeader, RelayError, Route, WatchCreated, format_hash_header,
};
use reqwest::header::HeaderMap;
use reqwest::{RequestBuilder, Response};

use crate::core::Core;
use crate::error::ClientError;

/// An error body is at most this long; more is not a `relay-error`.
const ERROR_BODY_MAX: usize = 1024;
/// Longest wait for the answer of a query, reply head included.
const QUERY_TIMEOUT: Duration = Duration::from_secs(15);
/// A query's reply head is at most this long (§8.9).
const QUERY_HEAD_MAX: usize = 61440;

/// The error an answer means. Pure, so malformed answers can be tested without a relay.
pub(crate) fn map_error(
    status: u16,
    headers: &HeaderMap,
    body: &[u8],
) -> (ClientError, Option<u64>) {
    let quota = quota_status(headers);
    let relay = RelayError::decode(body).ok();
    let time = relay.as_ref().and_then(|e| e.time);
    let error = match relay {
        Some(e) => ClientError::Relay {
            code: e.code,
            retry_after: e.retry_after,
            quota,
        },
        None if status == 404 => ClientError::Relay {
            code: Error::NotFound,
            retry_after: None,
            quota,
        },
        None => ClientError::Status(status),
    };
    (error, time)
}

/// The `HF-Quota-Status` of an answer; a malformed one counts as absent.
pub(crate) fn quota_status(headers: &HeaderMap) -> Option<QuotaStatusHeader> {
    let v = headers.get("hf-quota-status")?.to_str().ok()?;
    QuotaStatusHeader::parse(v).ok()
}

/// At most `max` bytes of the body; `None` when there are more or the read fails.
pub(crate) async fn read_capped(mut resp: Response, max: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = resp.chunk().await {
        if out.len() + chunk.len() > max {
            return None;
        }
        out.extend_from_slice(&chunk);
    }
    Some(out)
}

/// A pipe request for a caller that makes it itself: nothing here opens a connection.
pub struct Described {
    /// The whole URL.
    pub url: String,
    /// The headers, those [`crate::RelayClient`] sends.
    pub headers: Vec<(String, String)>,
}

/// The `PUT` of `length` bytes as object `(mailbox, transfer, n)` at the relay `url` (§8.6).
#[must_use]
pub fn described_put(
    url: &str,
    (mailbox, transfer, n): (Id16, Id16, u64),
    token: &[u8; 16],
    length: u64,
) -> Described {
    let route = Route::Pipe(mailbox, transfer, n);
    let token = format_hash_header(&ids::relay_token(token));
    Described {
        url: format!("{}{}", url.trim_end_matches('/'), route.target()),
        headers: vec![
            ("HF-Token".into(), token),
            ("Content-Length".into(), length.to_string()),
        ],
    }
}

/// The `GET` of object `(transfer, n)` from the mailbox of `keys`, signed at `now` with the relay
/// `url` as origin (§8.3: good for 10 minutes), for the sender that holds `token`.
#[must_use]
pub fn described_get(
    url: &str,
    keys: &MailboxKey,
    (transfer, n): (Id16, u64),
    token: &[u8; 16],
    now: u64,
) -> Described {
    let route = Route::Pipe(ids::mailbox_id(&keys.public()), transfer, n);
    let auth = keys.sign_owner_request("GET", &route.target(), url, now, &kdf::hash(b""));
    let mut headers: Vec<_> = auth
        .headers()
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
    let hash = crate::handshake::token_hash(token);
    headers.push(("HF-Token-Hash".into(), format_hash_header(&hash)));
    Described {
        url: format!("{}{}", url.trim_end_matches('/'), route.target()),
        headers,
    }
}

impl Core {
    pub(crate) fn url(&self, route: &Route) -> String {
        format!("{}{}", self.config.url, route.target())
    }

    /// `HF-Key`, `HF-Time` and `HF-Sig` of an empty-bodied owner request (§8.3).
    pub(crate) fn owner(&self, req: RequestBuilder, method: &str, route: &Route) -> RequestBuilder {
        let auth = self.keys.mailbox.sign_owner_request(
            method,
            &route.target(),
            &self.config.origin,
            self.now(),
            &kdf::hash(b""),
        );
        auth.headers()
            .into_iter()
            .fold(req, |r, (k, v)| r.header(k, v))
    }

    /// Turns a non-success answer into its error, learning the relay clock from `auth-failed`.
    /// The second value says the answer was `auth-failed` with a time, so the request may be signed again.
    pub(crate) async fn failure(&self, resp: Response) -> (ClientError, bool) {
        let (status, headers) = (resp.status().as_u16(), resp.headers().clone());
        let body = read_capped(resp, ERROR_BODY_MAX).await.unwrap_or_default();
        let (error, time) = map_error(status, &headers, &body);
        match (error.code(), time) {
            (Some(Error::AuthFailed), Some(t)) => {
                self.learn_time(t);
                (error, true)
            }
            _ => (error, false),
        }
    }

    /// `GET /v1/capabilities` (§8.13).
    pub(crate) async fn capabilities(&self) -> Result<Capabilities, ClientError> {
        let resp = self
            .http()
            .get(self.url(&Route::Capabilities))
            .send()
            .await?;
        if !resp.status().is_success() {
            return Err(self.failure(resp).await.0);
        }
        let body = read_capped(
            resp,
            usize::try_from(CAPABILITIES_MAX).unwrap_or(usize::MAX),
        )
        .await
        .ok_or(ClientError::Protocol)?;
        Capabilities::decode(&body).map_err(|_| ClientError::Protocol)
    }

    /// `HEAD /v1/presence/{mailbox}` (§8.11): the receiver's quota when the sender token is live there,
    /// `None` when it is not (the relay answers `404` and says nothing more).
    pub(crate) async fn presence(
        &self,
        mailbox: Id16,
        relay_token: &[u8; 32],
    ) -> Result<Option<QuotaStatusHeader>, ClientError> {
        let url = self.url(&Route::Presence(mailbox));
        let token = hf_proto::relay::format_hash_header(relay_token);
        let resp = self
            .http()
            .head(url)
            .header("HF-Token", token)
            .send()
            .await?;
        match resp.status().as_u16() {
            200 => Ok(Some(
                quota_status(resp.headers()).ok_or(ClientError::Protocol)?,
            )),
            404 => Ok(None),
            _ => Err(self.failure(resp).await.0),
        }
    }

    /// `POST /v1/pair/{nameplate}/watch` (§9.2 rule 6): `body` is a `watch-request`; `token` is the
    /// relay token shown in `HF-Token`; returns the `expires` the relay accepted.
    pub(crate) async fn pair_watch(
        &self,
        nameplate: &str,
        token: &[u8; 32],
        body: Vec<u8>,
    ) -> Result<u64, ClientError> {
        let url = self.url(&Route::PairWatch(nameplate.to_owned()));
        let req = self
            .http()
            .post(url)
            .header("HF-Token", format_hash_header(token))
            .body(body);
        let resp = req.send().await?;
        if resp.status().as_u16() != 202 {
            return Err(self.failure(resp).await.0);
        }
        let body = read_capped(resp, ERROR_BODY_MAX).await;
        let created = body.and_then(|body| WatchCreated::decode(&body).ok());
        Ok(created.ok_or(ClientError::Protocol)?.expires)
    }

    /// `POST /v1/wake/{mailbox}` (§8.8): `body` is a `wake-request`; `Ok` when the wake was sent.
    pub(crate) async fn wake(
        &self,
        mailbox: Id16,
        relay_token: &[u8; 32],
        body: Vec<u8>,
    ) -> Result<(), ClientError> {
        let url = self.url(&Route::Wake(mailbox));
        let token = format_hash_header(relay_token);
        let req = self.http().post(url).header("HF-Token", token).body(body);
        let resp = req.send().await?;
        match resp.status().as_u16() {
            202 => Ok(()),
            _ => Err(self.failure(resp).await.0),
        }
    }

    /// The query `route` of §8.9: the live device's reply bytes, or `None` when it is not live,
    /// refuses, or does not answer in time (the relay answers `404`).
    pub(crate) async fn query(
        &self,
        route: Route,
        relay_token: &[u8; 32],
    ) -> Result<Option<Vec<u8>>, ClientError> {
        let url = self.url(&route);
        let token = format_hash_header(relay_token);
        let req = self
            .http()
            .get(url)
            .header("HF-Token", token)
            .timeout(QUERY_TIMEOUT);
        let resp = req.send().await?;
        match resp.status().as_u16() {
            200 => read_capped(resp, QUERY_HEAD_MAX)
                .await
                .map(Some)
                .ok_or(ClientError::Protocol),
            404 => Ok(None),
            _ => Err(self.failure(resp).await.0),
        }
    }

    /// `POST /v1/watch/{mailbox}` (§8.7): `body` is a `watch-request`; returns the `expires` accepted.
    pub(crate) async fn watch(
        &self,
        mailbox: Id16,
        relay_token: &[u8; 32],
        body: Vec<u8>,
    ) -> Result<u64, ClientError> {
        let url = self.url(&Route::Watch(mailbox));
        let token = format_hash_header(relay_token);
        let req = self.http().post(url).header("HF-Token", token).body(body);
        let resp = req.send().await?;
        if resp.status().as_u16() != 202 {
            return Err(self.failure(resp).await.0);
        }
        let body = read_capped(resp, ERROR_BODY_MAX).await;
        let created = body.and_then(|body| WatchCreated::decode(&body).ok());
        Ok(created.ok_or(ClientError::Protocol)?.expires)
    }
}

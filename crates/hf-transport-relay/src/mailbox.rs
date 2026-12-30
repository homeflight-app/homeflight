//! The server mailbox (§8.10): an owner's calls over HTTP, with its mailbox key, and the `PUT` of objects
//! with a send token.

use hf_crypto::ids;
use hf_crypto::kdf;
use hf_crypto::keys::Signer;
use hf_proto::common::Id16;
use hf_proto::envelope::chunk::object_max;
use hf_proto::limits::MAILBOX_LIST_MAX;
use hf_proto::relay::{MailboxItem, MailboxList, Route, TokenUpdate, format_hash_header};
use reqwest::{Method, Response};

use crate::config::{RelayConfig, RelayKeys};
use crate::core::Core;
use crate::error::ClientError;
use crate::http::read_capped;

/// A device's view of the server mailbox of its own relay (§8.10).
pub struct MailboxClient {
    core: Core,
}

impl MailboxClient {
    /// A client for the relay of `config` with the mailbox key of `keys`; nothing is sent until a call.
    ///
    /// # Errors
    /// `Insecure` for a URL that is not `https://` without `dev`, or a TLS setup that fails.
    pub fn new(config: RelayConfig, keys: RelayKeys) -> Result<Self, ClientError> {
        Ok(MailboxClient {
            core: Core::new(config, keys, None)?,
        })
    }

    /// The mailbox id of this device's mailbox key.
    fn mailbox(&self) -> Id16 {
        ids::mailbox_id(&self.core.keys.mailbox.public())
    }

    /// An owner request (§8.3), signed with the body hash and signed again once when the relay returns
    /// its clock.
    async fn owner_request(
        &self,
        method: Method,
        route: &Route,
        body: &[u8],
    ) -> Result<Response, ClientError> {
        let hash = kdf::hash(body);
        for attempt in 0..2 {
            let auth = self.core.keys.mailbox.sign_owner_request(
                method.as_str(),
                &route.target(),
                &self.core.config.origin,
                self.core.now(),
                &hash,
            );
            let mut req = self
                .core
                .http()
                .request(method.clone(), self.core.url(route));
            for (name, value) in auth.headers() {
                req = req.header(name, value);
            }
            let resp = req.body(body.to_vec()).send().await?;
            if resp.status().is_success() {
                return Ok(resp);
            }
            let (error, retry) = self.core.failure(resp).await;
            if !retry || attempt == 1 {
                return Err(error);
            }
        }
        Err(ClientError::Protocol)
    }

    /// `PUT /v1/mailbox/{mailbox}/{transfer}/{n}` with `send_token`: one object, stored as received.
    ///
    /// # Errors
    /// `Relay` with `QuotaExceeded` over `transfer_max`, `NotFound` when the token is not known or the
    /// mailbox is not enabled, and transport errors.
    pub async fn put(
        &self,
        mailbox: &Id16,
        transfer: &Id16,
        n: u64,
        bytes: Vec<u8>,
        send_token: &[u8; 16],
    ) -> Result<(), ClientError> {
        let route = Route::MailboxObject(*mailbox, *transfer, n);
        let relay_token = ids::relay_token(send_token);
        let resp = self
            .core
            .put()
            .put(self.core.url(&route))
            .header("HF-Token", format_hash_header(&relay_token))
            .body(bytes)
            .send()
            .await?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(self.core.failure(resp).await.0)
        }
    }

    /// `POST /v1/mailbox/{mailbox}/tokens`: persists the token hashes accepted while offline.
    ///
    /// # Errors
    /// The relay's error, and transport errors.
    pub async fn tokens(&self, update: &TokenUpdate) -> Result<(), ClientError> {
        let route = Route::MailboxTokens(self.mailbox());
        let body = update.encode();
        self.owner_request(Method::POST, &route, &body).await?;
        Ok(())
    }

    /// `GET /v1/mailbox/{mailbox}`: one item per transfer held.
    ///
    /// # Errors
    /// The relay's error, `Protocol` when the body does not decode, and transport errors.
    pub async fn list(&self) -> Result<Vec<MailboxItem>, ClientError> {
        let route = Route::MailboxList(self.mailbox());
        let resp = self.owner_request(Method::GET, &route, &[]).await?;
        let max = usize::try_from(MAILBOX_LIST_MAX).unwrap_or(usize::MAX);
        let body = read_capped(resp, max).await.ok_or(ClientError::Protocol)?;
        MailboxList::decode(&body)
            .map(|list| list.0)
            .map_err(|_| ClientError::Protocol)
    }

    /// `GET /v1/mailbox/{mailbox}/{transfer}/{n}`: the object's bytes. A declared answer above the §6.1
    /// maximum for object `n` is refused before reading.
    ///
    /// # Errors
    /// The relay's error, `Protocol` when the answer is too large or shorter than declared, and transport
    /// errors.
    pub async fn get(&self, transfer: &Id16, n: u64) -> Result<Vec<u8>, ClientError> {
        let route = Route::MailboxObject(self.mailbox(), *transfer, n);
        let resp = self.owner_request(Method::GET, &route, &[]).await?;
        let max = object_max(n);
        let expected = resp.content_length();
        if expected.is_some_and(|length| length > max) {
            return Err(ClientError::Protocol);
        }
        let length = usize::try_from(max).unwrap_or(usize::MAX);
        let bytes = read_capped(resp, length)
            .await
            .ok_or(ClientError::Protocol)?;
        if expected.is_some_and(|declared| declared != bytes.len() as u64) {
            return Err(ClientError::Protocol);
        }
        Ok(bytes)
    }

    /// `DELETE /v1/mailbox/{mailbox}/{transfer}`: deletes every object of the transfer.
    ///
    /// # Errors
    /// The relay's error, and transport errors.
    pub async fn delete(&self, transfer: &Id16) -> Result<(), ClientError> {
        let route = Route::MailboxTransfer(self.mailbox(), *transfer);
        self.owner_request(Method::DELETE, &route, &[]).await?;
        Ok(())
    }
}

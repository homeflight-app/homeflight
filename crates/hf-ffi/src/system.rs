//! The uploads and downloads the system runs for the app. The headers of a request
//! hold a token or a signature, so these types have no `Debug`.

#![deny(unsafe_code)]

use hf_core::api as core;

use crate::core::HfCore;

/// One header to set.
#[derive(Clone, uniffi::Record)]
pub struct HttpHeader {
    /// Its name.
    pub name: String,
    /// Its value.
    pub value: String,
}

/// One request the system makes for the app.
#[derive(Clone, uniffi::Record)]
pub struct HttpRequest {
    /// The object it moves: what `pipe_done` is given back.
    pub n: i64,
    /// `PUT` or `GET`.
    pub method: String,
    /// The whole URL.
    pub url: String,
    /// The headers to set.
    pub headers: Vec<HttpHeader>,
    /// What a `PUT` sends.
    pub body_file: Option<String>,
    /// Where a `GET`'s answer goes before `pipe_done`.
    pub download_to: Option<String>,
}

impl From<core::HttpRequest> for HttpRequest {
    fn from(r: core::HttpRequest) -> Self {
        let path = |p: std::path::PathBuf| p.to_string_lossy().into_owned();
        let headers = r.headers.into_iter();
        HttpRequest {
            n: i64::try_from(r.n).unwrap_or(i64::MAX),
            method: r.method,
            url: r.url,
            headers: headers
                .map(|(name, value)| HttpHeader { name, value })
                .collect(),
            body_file: r.body_file.map(path),
            download_to: r.download_to.map(path),
        }
    }
}

#[uniffi::export]
impl HfCore {
    /// The requests that move what is left of the transfer `id`.
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // UniFFI hands over owned values
    pub fn pipe_requests(&self, id: String) -> Vec<HttpRequest> {
        let all = self.core.pipe_requests(&id);
        all.into_iter().map(Into::into).collect()
    }

    /// The system has no request of the send `id` left: the engine takes it back now.
    #[allow(clippy::needless_pass_by_value)] // UniFFI hands over owned values
    pub fn pipe_idle(&self, id: String) {
        self.core.pipe_idle(&id);
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl HfCore {
    /// The result of the request for object `n`; a number out of range counts for nothing.
    pub async fn pipe_done(&self, id: String, n: i64, ok: bool, status: i64) {
        let (Ok(n), Ok(status)) = (u64::try_from(n), u16::try_from(status)) else {
            return;
        };
        self.core.pipe_done(&id, n, ok, status).await;
    }
}

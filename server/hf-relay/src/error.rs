//! `relay-error` answers (§12): an HTTP status and a body that carries the code and nothing else.

use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use hf_proto::Error;
use hf_proto::relay::RelayError;

/// A §12 error with the optional fields of `relay-error`.
#[derive(Debug, Clone, Copy)]
pub struct ApiError {
    /// The code.
    pub code: Error,
    /// Seconds to wait before retrying.
    pub retry_after: Option<u64>,
    /// The relay clock, sent with `auth-failed` (§8.3).
    pub time: Option<u64>,
}

impl From<Error> for ApiError {
    fn from(code: Error) -> Self {
        ApiError {
            code,
            retry_after: None,
            time: None,
        }
    }
}

impl ApiError {
    /// The `relay-error` body.
    #[must_use]
    pub fn body(&self) -> RelayError {
        RelayError {
            code: self.code,
            retry_after: self.retry_after,
            time: self.time,
            ext: hf_proto::common::Ext::default(),
        }
    }

    /// The HTTP status of the code (§12).
    #[must_use]
    pub fn status(&self) -> StatusCode {
        match self.code {
            Error::BadRequest
            | Error::UnsupportedVersion
            | Error::CriticalUnknown
            | Error::PowInvalid
            | Error::Replay => StatusCode::BAD_REQUEST,
            Error::AuthFailed => StatusCode::UNAUTHORIZED,
            Error::AttestationFailed | Error::Unlicensed => StatusCode::FORBIDDEN,
            Error::NotFound => StatusCode::NOT_FOUND,
            Error::NotConnected | Error::NameplateUsed => StatusCode::CONFLICT,
            Error::RateLimited | Error::QuotaExceeded => StatusCode::TOO_MANY_REQUESTS,
            Error::TooLarge => StatusCode::PAYLOAD_TOO_LARGE,
            Error::Expired => StatusCode::GONE,
            Error::PeerGone | Error::PushFailed => StatusCode::BAD_GATEWAY,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        if self.code == Error::NotFound {
            return StatusCode::NOT_FOUND.into_response();
        }
        (
            self.status(),
            [(header::CONTENT_TYPE, "application/cbor")],
            self.body().encode(),
        )
            .into_response()
    }
}

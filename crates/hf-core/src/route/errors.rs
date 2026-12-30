//! What a failed push becomes: whether to try again, and the error the caller ends with.

use hf_proto::common::Id16;

use super::{UNCONFIRMED, Watch};
use crate::error::Error;
use crate::outgoing::Spool;
use crate::state;

/// Once every object went out, any failure leaves the same doubt: did it arrive?
pub(super) fn unconfirmed(error: Error, spool: &Spool, watch: Option<&Watch<'_>>) -> Error {
    let all = spool.delivered() > spool.len() as u64;
    match error {
        Error::Iroh(text) if text == UNCONFIRMED => Error::Iroh(text),
        other if all && watch.is_some() => Error::Iroh(format!("{UNCONFIRMED}: {other}")),
        other => other,
    }
}

pub(super) fn retryable(error: &Error) -> bool {
    matches!(error, Error::Iroh(_) | Error::Relay(_))
}

/// The relay's daily limit spent is `QuotaToday`, with when it resets. Not in a build with no direct path, an
/// iPhone's extension: there it is a failed try like any other, for the app may still send it directly.
pub(super) fn quota(error: Error, transfer: Id16) -> Error {
    let header = match &error {
        Error::Relay(hf_transport_relay::ClientError::Relay {
            code: hf_proto::Error::QuotaExceeded,
            quota: header,
            ..
        }) if cfg!(feature = "iroh") => header,
        _ => return error,
    };
    let resets = header
        .as_ref()
        .map_or_else(|| (state::now() / 86_400 + 1) * 86_400, |q| q.resets);
    Error::QuotaToday {
        resets,
        tid: transfer,
    }
}

pub(super) fn give_up(error: Error, transfer: Id16) -> Error {
    let hint = format!(
        "resume with `hf-cli send --resume {}`",
        hex::encode(transfer)
    );
    match error {
        Error::Iroh(text) => Error::Iroh(format!("{text}; {hint}")),
        other => Error::Iroh(format!("{other}; {hint}")),
    }
}

pub(super) fn both(iroh: &Error, relay: &Error) -> Error {
    Error::Iroh(format!("direct: {iroh}; mailbox: {relay}"))
}

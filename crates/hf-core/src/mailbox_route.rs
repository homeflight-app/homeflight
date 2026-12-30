//! The server mailbox as a route (wire §8.10): a send is left in the receiver's mailbox on its relay
//! when the plan says so, and pulled by the receiver when it connects. Only where the relay of the
//! receiver announces it.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use hf_crypto::keys::{MailboxKey, NodeKey};
use hf_transport_relay::{ClientError, MailboxClient, RelayConfig, RelayKeys};
use tokio::sync::Notify;

use crate::api::Core;
use crate::error::Error;
use crate::state::State;

mod pull;
mod send;

pub(crate) use pull::{Fetched, Puller, Step};

/// How long a relay's answer is kept: the `max-age` of its capabilities.
const KEPT: Duration = Duration::from_hours(1);
/// The longest a relay is waited for: a send and a forecast ask.
const WAIT: Duration = Duration::from_secs(3);

#[derive(Default)]
pub(crate) struct Mail {
    /// By origin: when it was asked, and the largest send its mailbox takes.
    offers: Mutex<HashMap<String, (Instant, Option<u64>)>>,
    /// A push arrived: look into the mailbox now.
    pub(crate) nudge: Notify,
}

/// The relay at `origin`, with the pinned certificate when it is this device's own.
fn config(state: &State, origin: &str) -> Result<RelayConfig, Error> {
    let own = state.relay.as_ref();
    let mut config = RelayConfig::new(origin.to_owned(), origin.to_owned());
    config.dev = own.is_some_and(|r| r.dev);
    let pin = own.filter(|r| r.url == origin);
    let pin = pin.and_then(|r| r.pin_cert.as_deref());
    config.pinned_cert = pin.map(hex::decode).transpose()?;
    Ok(config)
}

/// A client that can only `PUT`: what a sender does carries the send token and no signature.
fn sender(state: &State, origin: &str) -> Result<MailboxClient, Error> {
    let keys = RelayKeys {
        mailbox: MailboxKey::from_seed(&[0; 32]),
        node: NodeKey::from_seed(&[0; 32]),
    };
    Ok(MailboxClient::new(config(state, origin)?, keys)?)
}

fn full(error: &ClientError) -> bool {
    matches!(error, ClientError::Relay { code, .. } if *code == hf_proto::Error::QuotaExceeded)
}

impl Core {
    /// The largest send the server mailbox of the relay at `origin` takes; `None` when it has none or
    /// does not answer.
    pub(crate) async fn mailbox_offer(&self, state: &State, origin: &str) -> Option<u64> {
        let offers = &self.inner.queue.mail.offers;
        // Its own scope: the lock must not live across the request.
        {
            let held = offers.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some((at, max)) = held.get(origin)
                && at.elapsed() < KEPT
            {
                return *max;
            }
        }
        let config = config(state, origin).ok()?;
        let asked = hf_transport_relay::capabilities(config, None);
        let said = tokio::time::timeout(WAIT, asked).await.ok()?.ok()?;
        let max = said.limits.mailbox_transfer_max.filter(|_| said.mailbox);
        let mut held = offers.lock().unwrap_or_else(PoisonError::into_inner);
        held.insert(origin.to_owned(), (Instant::now(), max));
        max
    }
}

//! The relay pipe (§8.6): one object at a time, `PUT` into the receiver's mailbox and `GET` from this
//! device's own when its live connection offers it. The relay stores none of it.

use std::sync::Arc;
use std::time::Duration;

use hf_crypto::keys::{MailboxKey, NodeKey, Signer};
use hf_proto::common::{Id16, PublicKey};
use hf_proto::identity::card::SignedCard;
use hf_proto::relay::PipeOffer;
use hf_transport_relay::{ClientError, Event, RelayClient, RelayConfig, RelayKeys, token_hash};
use tokio::sync::{Notify, mpsc};

use crate::api::Core;
use crate::error::Error;
use crate::guardian::persons;
use crate::push::answers::Answers;
use crate::source::fit;
use crate::state::{self, Device, State};

/// Tries of the presence check before the mailbox is given up on.
const WAITS: u32 = 5;

/// How long each waits.
const WAIT: Duration = Duration::from_millis(200);

/// Where a transfer's objects go: a mailbox and the token that opens it (§8.2).
pub struct Target {
    /// The receiver's mailbox on its relay.
    pub mailbox: Id16,
    /// The token it gave this device to send with.
    pub token: [u8; 16],
    /// The receiver's identity.
    pub identity: PublicKey,
    /// The URL of the relay that holds the mailbox, from the receiver's card.
    pub origin: String,
}

/// The mailbox of `identity`, from its card: the entry for this device's relay.
///
/// # Errors
/// `Usage` when the device or a relay in its card is missing; `Proto` for a card that does not decode;
/// `Json` for a stored string that is not hex.
pub fn target(state: &State, identity: &PublicKey, token: [u8; 16]) -> Result<Target, Error> {
    let hex = hex::encode(identity);
    let (signed, name) = match state.devices.iter().find(|d| d.identity == hex) {
        Some(d) => (SignedCard::decode(&hex::decode(&d.card)?)?, d.name.clone()),
        None => persons::card_of(state, &hex)
            .ok_or_else(|| Error::Usage("the other computer is not paired".into()))?,
    };
    let origin = state.relay.as_ref().map(|r| r.url.as_str());
    let entry = signed
        .unverified()
        .relays
        .iter()
        .find(|r| Some(r.origin.as_str()) == origin)
        .or_else(|| signed.unverified().relays.first())
        .ok_or_else(|| Error::Usage(format!("the card of {name} names no relay")))?;
    if entry.mailbox == [0; 16] {
        return Err(Error::Usage(format!(
            "the card of {name} has no mailbox: pair again"
        )));
    }
    Ok(Target {
        mailbox: entry.mailbox,
        token,
        identity: *identity,
        origin: entry.origin.clone(),
    })
}

/// This device's mailbox, taking the offers its live connection sends. One task owns the live events:
/// it has each query answered in its own task and forwards pipe offers to [`Receiver::offer`].
pub struct Receiver {
    client: Arc<RelayClient>,
    offers: mpsc::UnboundedReceiver<PipeOffer>,
    /// The object whose bytes did not come whole, until [`Receiver::take_failed`].
    failed: Option<(Id16, u64)>,
}

impl Receiver {
    /// Connects, registers the token peers send with and waits until the relay knows it: a `PUT` before
    /// that is refused and nothing retries it (§8.6 rule 1). `connected` is notified now and after each
    /// reconnection.
    ///
    /// # Errors
    /// `Usage` without a relay or with a seed that does not read; `Relay` when the relay never takes it.
    pub async fn open(state: &State, connected: Arc<Notify>) -> Result<Self, Error> {
        Self::open_for(state, connected, None).await
    }

    /// [`Receiver::open`], answering queries with what `core` holds when each arrives.
    pub(crate) async fn open_for(
        state: &State,
        connected: Arc<Notify>,
        core: Option<&Core>,
    ) -> Result<Self, Error> {
        let (client, events) = connect(state).await?;
        let (tokens, hashes) = token_hashes(state);
        let mailbox = hf_crypto::ids::mailbox_id(
            &MailboxKey::from_seed(&state::seed(&state.mailbox)?).public(),
        );
        client.register_tokens(&hashes, &[]);
        if let Some(token) = tokens.first() {
            let mut known = false;
            for _ in 0..WAITS {
                if client.presence(&mailbox, token).await?.is_some() {
                    known = true;
                    break;
                }
                tokio::time::sleep(WAIT).await;
            }
            if !known {
                return Err(Error::Relay(ClientError::Protocol));
            }
        }
        let client = Arc::new(client);
        let offers = listen(&client, events, Answers::new(state, core), connected);
        Ok(Receiver {
            client,
            offers,
            failed: None,
        })
    }

    /// Opens without waiting for the relay: the token hashes go in the first hello, so no presence
    /// check is needed, and a failed first try keeps reconnecting in the background.
    pub(crate) fn open_background(
        state: &State,
        connected: Arc<Notify>,
        core: Option<&Core>,
    ) -> Result<Self, Error> {
        let (_, hashes) = token_hashes(state);
        let (config, keys) = relay_parts(state)?;
        let (client, events) = RelayClient::connect_background(config, keys, &hashes)?;
        let client = Arc::new(client);
        let offers = listen(&client, events, Answers::new(state, core), connected);
        Ok(Receiver {
            client,
            offers,
            failed: None,
        })
    }

    /// This connection, to `PUT` answers with while the mailbox is being read.
    #[must_use]
    pub fn outbox(&self) -> Arc<RelayClient> {
        Arc::clone(&self.client)
    }

    /// The next object a sender `PUT`s into this mailbox, fetched at once into `bytes`: its transfer
    /// id and index.
    ///
    /// # Errors
    /// `Relay` when the live connection ends or the object cannot be fetched.
    pub async fn next(&mut self, bytes: &mut Vec<u8>) -> Result<(Id16, u64), Error> {
        let offer = self.offer().await?;
        self.fetch(offer, bytes).await
    }

    /// The next offer, passing over a chunk of a transfer that is `held`; safe to cancel.
    pub(crate) async fn offer_unless(
        &mut self,
        held: impl Fn(&Id16) -> bool,
    ) -> Result<PipeOffer, Error> {
        loop {
            let offer = self.offer().await?;
            if offer.n == 0 || !held(&offer.transfer) {
                return Ok(offer);
            }
        }
    }

    /// The next object of the transfer `wanted`, its index; `None` for one of more than `largest`
    /// bytes, left where it is. Offers of other transfers are left too.
    pub(crate) async fn next_of(
        &mut self,
        bytes: &mut Vec<u8>,
        wanted: &Id16,
        largest: u64,
    ) -> Result<Option<u64>, Error> {
        loop {
            let offer = self.offer().await?;
            if offer.transfer != *wanted {
                continue;
            }
            if offer.length > largest {
                return Ok(None);
            }
            return Ok(Some(self.fetch(offer, bytes).await?.1));
        }
    }

    /// The next offer of the live connection; safe to cancel.
    async fn offer(&mut self) -> Result<PipeOffer, Error> {
        self.offers
            .recv()
            .await
            .ok_or(Error::Relay(ClientError::Closed))
    }

    /// The bytes of an offered object, read into `bytes`.
    pub(crate) async fn fetch(
        &mut self,
        offer: PipeOffer,
        bytes: &mut Vec<u8>,
    ) -> Result<(Id16, u64), Error> {
        fit(bytes, offer.n, offer.length)?;
        // It gives up by itself when the sender is not there or no byte comes.
        let got = self
            .client
            .recv_object(&offer.transfer, offer.n, None, bytes)
            .await;
        // A stale offer is refused with no byte sent: nothing of it came half way.
        if got.is_err() && !bytes.is_empty() {
            self.failed = Some((offer.transfer, offer.n));
        }
        got?;
        Ok((offer.transfer, offer.n))
    }

    /// The object that failed half way, once.
    pub(crate) fn take_failed(&mut self) -> Option<(Id16, u64)> {
        self.failed.take()
    }

    /// Ends the connection, also while a send still holds the client: its `PUT` goes on.
    pub async fn close(self) {
        self.client.leave();
        if let Some(client) = Arc::into_inner(self.client) {
            client.close().await;
        }
    }
}

/// This device's send tokens and their hashes for the relay.
pub(crate) fn token_hashes(state: &State) -> (Vec<[u8; 16]>, Vec<[u8; 32]>) {
    let tokens: Vec<[u8; 16]> = state
        .heard_devices()
        .flat_map(Device::registered_tokens)
        .collect();
    let hashes = tokens.iter().map(token_hash).collect();
    (tokens, hashes)
}

/// Starts the task that answers queries and forwards offers and connection changes.
fn listen(
    client: &Arc<RelayClient>,
    events: mpsc::Receiver<Event>,
    answers: Answers,
    connected: Arc<Notify>,
) -> mpsc::UnboundedReceiver<PipeOffer> {
    let (offers_tx, offers) = mpsc::unbounded_channel();
    let answering = Arc::downgrade(client);
    tokio::spawn(async move {
        let mut events = events;
        while let Some(event) = events.recv().await {
            match event {
                Event::Query(query) => answers.spawn(answering.clone(), query),
                Event::Connected(_) => {
                    connected.notify_one();
                    answers.connected(&answering);
                }
                Event::PipeOffer(offer) => answers.offer(offer, &offers_tx),
                _ => {}
            }
        }
    });
    offers
}

/// This device's relay address, TLS and keys.
pub(crate) fn relay_parts(state: &State) -> Result<(RelayConfig, RelayKeys), Error> {
    let relay = state
        .relay
        .as_ref()
        .ok_or_else(|| Error::Usage("set a relay first: `hf-cli relay set <url>`".into()))?;
    let mut config = RelayConfig::new(relay.url.clone(), relay.url.clone());
    config.dev = relay.dev;
    config.pinned_cert = relay.pin_cert.as_deref().map(hex::decode).transpose()?;
    let keys = RelayKeys {
        mailbox: MailboxKey::from_seed(&state::seed(&state.mailbox)?),
        node: NodeKey::from_seed(&state::seed(&state.node)?),
    };
    Ok((config, keys))
}

/// A client of this device's relay, with its mailbox and node keys.
async fn connect(state: &State) -> Result<(RelayClient, mpsc::Receiver<Event>), Error> {
    let (config, keys) = relay_parts(state)?;
    Ok(RelayClient::connect(config, keys).await?)
}

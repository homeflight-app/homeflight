//! This device: its identity, its name and its relay.

use std::sync::{MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use age::secrecy::ExposeSecret;
use hf_crypto::envelope::PrekeySecret;
use hf_crypto::keys::{MailboxKey, NodeKey, Signer};
use hf_crypto::random;
use hf_proto::identity::card::ANDROID_TABLET;
use hf_transport_relay::{RelayClient, RelayKeys};

use super::{Core, Event, Platform};
use crate::error::Error;
#[cfg(feature = "iroh")]
use crate::net::iroh_relay;
use crate::state::{self, IrohRelay, PrekeyEntry, Relay, State, Store};
use crate::{card, guardian};

/// The shortest time between two iroh relays a running service takes: each opens its connections again,
/// and a relay could announce another one every time.
const TAKE_EVERY: Duration = Duration::from_hours(1);

/// A build without iroh cannot read an iroh relay's URL, so it sets none.
#[cfg(not(feature = "iroh"))]
fn iroh_relay(
    _url: &str,
    _dev: bool,
    _pin_cert: Option<&std::path::Path>,
) -> Result<IrohRelay, Error> {
    Err(Error::Usage("this build has no iroh".into()))
}

/// The iroh relay a relay announces as `url`, which is not to be trusted: one [`iroh_relay`] refuses is
/// none.
fn announced(url: Option<&str>, dev: bool) -> Option<IrohRelay> {
    let mut iroh = iroh_relay(url?, dev, None).ok()?;
    iroh.announced = true;
    Some(iroh)
}

/// This device, as a shell shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The name other devices see.
    pub name: String,
    /// The first 16 hex digits of the identity key.
    pub identity: String,
    /// The platform (§3.3 key 4).
    pub platform: u64,
    /// The relay origin; `None` without a relay.
    pub relay_url: Option<String>,
}

/// The relay [`Core::set_relay`] registers with.
#[derive(Debug, Clone)]
pub struct RelayConfig {
    /// Relay base URL.
    pub url: String,
    /// Allows `http://`: tests and local development only.
    pub dev: bool,
    /// A DER certificate to trust instead of the web roots.
    pub pin_cert: Option<Vec<u8>>,
    /// This user's own `iroh-relay`; `None` for the one the relay announces, if any.
    pub iroh_relay: Option<String>,
    /// A DER certificate to trust for the iroh relay instead of the web roots.
    pub iroh_pin_cert: Option<Vec<u8>>,
}

/// The state of a new identity: its seeds and first prekey.
pub(super) fn new_identity() -> Result<State, Error> {
    Ok(State {
        invitations: Vec::new(),
        name: "Homeflight".to_owned(),
        identity: hex::encode(random::bytes::<32>()?),
        mailbox: hex::encode(random::bytes::<32>()?),
        node: hex::encode(random::bytes::<32>()?),
        prekeys: vec![PrekeyEntry {
            created: state::now(),
            secret: PrekeySecret::generate()
                .to_secret()
                .expose_secret()
                .to_owned(),
        }],
        ..State::default()
    })
}

/// What `state` says of this device.
pub(super) fn info(state: &State, platform: Platform) -> Result<DeviceInfo, Error> {
    let identity = hex::encode(state::identity_key(state)?.public());
    Ok(DeviceInfo {
        name: state.name.clone(),
        identity: identity.chars().take(16).collect(),
        platform: if state.tablet {
            ANDROID_TABLET
        } else {
            platform as u64
        },
        relay_url: state.relay.as_ref().map(|r| r.url.clone()),
    })
}

impl Core {
    /// This device.
    #[must_use]
    pub fn device(&self) -> DeviceInfo {
        let device = self.inner.device.read();
        device.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Renames this device; a card it already has is replaced by the next one.
    ///
    /// # Errors
    /// `Usage` for a name outside 1 to 64 bytes; `Io`, `Json` and `Proto`.
    pub async fn set_name(&self, name: &str) -> Result<(), Error> {
        if !(1..=64).contains(&name.len()) {
            return Err(Error::Usage("the name must be 1 to 64 bytes".into()));
        }
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        name.clone_into(&mut state.name);
        if state.card.is_some() {
            card::replace_card(&mut state, state::now())?;
        }
        self.commit(&state)
    }

    /// Registers the mailbox with the relay (§8.4) and keeps it, with the iroh relay given or, without
    /// one, the announced.
    ///
    /// # Errors
    /// `Relay` when the registration fails; `Usage` for an iroh relay URL that does not parse; `Io`.
    pub async fn set_relay(&self, relay: RelayConfig) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        let dev = relay.dev;
        let direct_relay = relay
            .iroh_relay
            .map(|url| iroh_relay(&url, dev, None))
            .transpose()?
            .map(|mut iroh| {
                iroh.pin_cert = relay.iroh_pin_cert.map(hex::encode);
                iroh
            });
        let url = relay.url.trim_end_matches('/').to_owned();
        let said = register(&state, &url, dev, relay.pin_cert.clone()).await?;
        let relay = Relay {
            url,
            dev,
            pin_cert: relay.pin_cert.map(hex::encode),
        };
        let iroh = direct_relay.or_else(|| announced(said.as_deref(), dev));
        self.keep_relay(&mut state, relay, iroh)
    }

    /// Changes the relay `old` to `new` once that one answers. Another that the user chose meanwhile stays.
    ///
    /// # Errors
    /// As [`Core::set_relay`]; nothing is changed then.
    pub(crate) async fn replace_relay(&self, old: &str, new: &Relay) -> Result<(), Error> {
        // Not under the lock: a relay that does not answer would hold back every other change.
        let said = register(&self.inner.store.load()?, &new.url, new.dev, None).await?;
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        if state.relay.as_ref().is_none_or(|r| r.url != old) {
            return Ok(());
        }
        let iroh = announced(said.as_deref(), new.dev);
        self.keep_relay(&mut state, new.clone(), iroh)
    }

    /// Saves `relay`, where this device has just registered, and has the paired devices told.
    fn keep_relay(
        &self,
        state: &mut State,
        relay: Relay,
        iroh: Option<IrohRelay>,
    ) -> Result<(), Error> {
        // A watch's token is sealed to the keys of the relay's `hf-push` (§11.1).
        if state.relay.as_ref().is_some_and(|r| r.url != relay.url) {
            state.devices.iter_mut().for_each(|d| {
                d.watch_token = None;
                d.registered = 0;
            });
        }
        state.relay = Some(relay);
        state.iroh_relay = iroh;
        // The card names the mailbox this run registered (§3.3 key 10).
        let room = guardian::room(&self.inner.options.home);
        card::refresh_card(state, state::now(), room)?;
        self.commit(state)?;
        self.inner.changed.send_replace(());
        Ok(())
    }

    /// Takes the iroh relay that `from` announced as `url` to the running service, unless the user gave
    /// one, and opens the connections again if it is another.
    pub(crate) async fn follow(
        &self,
        from: Option<&Relay>,
        url: Option<String>,
    ) -> Result<(), Error> {
        // The state is also that of a process without iroh: it leaves what the app keeps.
        if !cfg!(feature = "iroh") {
            return Ok(());
        }
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        let kept = state.iroh_relay.as_ref();
        let same = |r: &&Relay| from.is_some_and(|from| from.url == r.url);
        let Some(relay) = state.relay.as_ref().filter(same) else {
            return Ok(());
        };
        let iroh = announced(url.as_deref(), relay.dev);
        if kept.is_some_and(|k| !k.announced)
            || kept.map(|k| &k.url) == iroh.as_ref().map(|i| &i.url)
        {
            return Ok(());
        }
        let mut taken = self.taken();
        if taken.is_some_and(|at| at.elapsed() < TAKE_EVERY) {
            return Ok(());
        }
        *taken = Some(Instant::now());
        state.iroh_relay = iroh;
        self.inner.store.save(&state)?;
        self.inner.changed.send_replace(());
        Ok(())
    }

    /// When the running service last took another iroh relay.
    pub(crate) fn taken(&self) -> MutexGuard<'_, Option<Instant>> {
        let taken = self.inner.iroh_taken.lock();
        taken.unwrap_or_else(PoisonError::into_inner)
    }

    /// Saves a changed state and tells the shell.
    pub(crate) fn commit(&self, state: &State) -> Result<(), Error> {
        let device = info(state, self.inner.options.platform)?;
        self.inner.store.save(state)?;
        *self
            .inner
            .device
            .write()
            .unwrap_or_else(PoisonError::into_inner) = device;
        self.inner.options.events.on_event(Event::Device);
        // The paired devices get the new card.
        self.inner.queue.back.notify_one();
        Ok(())
    }
}

/// Connects once to the relay, which registers this device's mailbox; returns the iroh relay it announces.
async fn register(
    state: &State,
    url: &str,
    dev: bool,
    pin_cert: Option<Vec<u8>>,
) -> Result<Option<String>, Error> {
    let keys = RelayKeys {
        mailbox: MailboxKey::from_seed(&state::seed(&state.mailbox)?),
        node: NodeKey::from_seed(&state::seed(&state.node)?),
    };
    let mut config = hf_transport_relay::RelayConfig::new(url.to_owned(), url.to_owned());
    config.dev = dev;
    config.pinned_cert = pin_cert;
    let (client, _events) = RelayClient::connect(config, keys).await?;
    let iroh = client.iroh_relay();
    client.close().await;
    Ok(iroh)
}

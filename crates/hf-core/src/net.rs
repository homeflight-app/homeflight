//! This device's iroh endpoint: our relay, direct paths and the local network, accepting only paired devices.

use std::path::Path;
use std::sync::Arc;

use hf_crypto::verify;
use hf_proto::identity::card::SignedCard;
use hf_transport_iroh::{Allow, Config, Greet, IrohTransport, is_n0_host};
use iroh::tls::CaTlsConfig;
use iroh::{EndpointAddr, EndpointId, RelayUrl, TransportAddr};
use rustls::pki_types::CertificateDer;

use crate::error::Error;
use crate::greeting;
use crate::guardian::persons;
use crate::state::{self, IrohRelay, State};

/// The iroh node ids this device accepts connections from: the paired devices' cards (§6.2 rule 2), and
/// those of the listed guardians and shared people.
/// A device whose card or node id does not read is left out: it simply cannot connect.
#[must_use]
pub fn allowed(state: &State) -> Vec<EndpointId> {
    let now = state::now();
    let mut ids = Vec::new();
    let paired = state
        .devices
        .iter()
        .filter_map(|d| SignedCard::decode(&hex::decode(&d.card).ok()?).ok());
    for signed in paired.chain(persons::cards(state)) {
        let Ok(card) = verify::card(signed, now) else {
            continue;
        };
        if let Ok(id) = EndpointId::from_bytes(&card.iroh.node_id) {
            ids.push(id);
        }
    }
    ids
}

/// Whether `node` is in the newest card of a paired device whose relation has not ended.
pub(crate) fn paired(state: &State, node: &EndpointId) -> bool {
    let mut current = state.heard_devices().filter(|d| !d.ended_by_peer);
    current.any(|d| {
        let card = hex::decode(&d.card).map(|card| SignedCard::decode(&card));
        card.is_ok_and(|c| c.is_ok_and(|c| c.unverified().iroh.node_id == *node.as_bytes()))
    })
}

/// Binds this device's endpoint: our `iroh-relay` when `relay set --iroh-relay` named one, direct paths
/// and the local network, which on iOS the app searches ([`told`]).
///
/// # Errors
/// `Usage` when the node seed or the stored relay is not readable; `Iroh` when the endpoint cannot be bound.
pub async fn bind(state: &State) -> Result<IrohTransport, Error> {
    let kept = state.clone();
    bind_for(state, move || Some(kept.clone())).await
}

/// [`bind`], greeting the devices of the state `current` gives when each connects.
pub(crate) async fn bind_for(
    state: &State,
    current: impl Fn() -> Option<State> + Send + Sync + 'static,
) -> Result<IrohTransport, Error> {
    let key = iroh::SecretKey::from_bytes(&state::seed(&state.node)?);
    let ids = allowed(state);
    let allow = Allow(Arc::new(move |peer: &EndpointId| ids.contains(peer)));
    let mut config = Config::new(key, allow);
    config.greet = Greet(Arc::new(move |to: &EndpointId| {
        greeting::say(&current()?, to.as_bytes())
    }));
    let relay = relay_url(state)?;
    config.told = told();
    config.mdns = config.told || !test_no_lan();
    config.port_mapping = true;
    config.direct = !test_ways("relay");
    config.relays = relay.into_iter().collect();
    config.relay_ca = pinned_ca(state)?;
    IrohTransport::bind(config)
        .await
        .map_err(|e| Error::Iroh(e.to_string()))
}

/// Whether the endpoint bound for `old` serves `new` as it is: the same key and relay, nobody more or less
/// to accept, and the same card to greet with.
pub(crate) fn serves(old: &State, new: &State) -> bool {
    let relay = |s: &State| {
        s.iroh_relay
            .as_ref()
            .map(|r| (r.url.clone(), r.pin_cert.clone()))
    };
    let ended = |s: &State| s.devices.iter().filter(|d| d.ended_by_peer).count();
    (&old.node, &old.card, ended(old)) == (&new.node, &new.card, ended(new))
        && relay(old) == relay(new)
        && allowed(old) == allowed(new)
}

/// Where to dial `node`: its id and, when this home has one, our relay to reach it through.
///
/// # Errors
/// `Iroh` when the node id in the card is not a public key; `Usage` for a stored relay that does not parse.
pub fn addr(state: &State, node: &[u8; 32]) -> Result<EndpointAddr, Error> {
    let id = EndpointId::from_bytes(node).map_err(|_| Error::Iroh("invalid node id".into()))?;
    let addrs: Vec<TransportAddr> = relay_url(state)?
        .map(TransportAddr::Relay)
        .into_iter()
        .collect();
    Ok(EndpointAddr::from_parts(id, addrs))
}

/// An `iroh-relay` as state keeps it, with the certificate `--iroh-pin-cert` names: parsed here so a typo
/// fails now, `https` unless `dev`, and never an n0 host.
///
/// # Errors
/// `Usage` for a URL that does not parse, `http://` without `dev`, or an n0 host; `Io` and `Usage` for the
/// certificate file.
pub fn iroh_relay(url: &str, dev: bool, pin_cert: Option<&Path>) -> Result<IrohRelay, Error> {
    let url = url.trim_end_matches('/');
    let parsed: RelayUrl = url
        .parse()
        .map_err(|_| Error::Usage(format!("invalid iroh relay URL: {url}")))?;
    if !dev && !matches!(parsed.scheme(), "https" | "wss") {
        return Err(Error::Usage(
            "an iroh relay that is not https:// needs --dev (development only)".into(),
        ));
    }
    if is_n0_host(&parsed) {
        return Err(Error::Usage(
            "the iroh relay cannot be a public n0 server".into(),
        ));
    }
    let pin_cert = pin_cert.map(std::fs::read).transpose()?.map(hex::encode);
    Ok(IrohRelay {
        url: url.to_owned(),
        pin_cert,
        announced: false,
    })
}

/// Whether `HF_TEST_NO_LAN` is `value` in a debug build; `relay` leaves only the iroh relay.
fn test_ways(value: &str) -> bool {
    cfg!(debug_assertions) && std::env::var("HF_TEST_NO_LAN").is_ok_and(|set| set == value)
}

/// Whether the app does the local search and tells us: on iOS, which allows no multicast. Debug builds take
/// `HF_TEST_NO_LAN=told` for it in tests.
pub(crate) fn told() -> bool {
    cfg!(target_os = "ios") || test_ways("told")
}

/// `HF_TEST_NO_LAN` set and not empty in a debug build; always false in a release build.
fn test_no_lan() -> bool {
    if !cfg!(debug_assertions) {
        return false;
    }
    std::env::var("HF_TEST_NO_LAN").is_ok_and(|value| !value.is_empty())
}

/// The relay this home uses, as iroh reads it.
fn relay_url(state: &State) -> Result<Option<RelayUrl>, Error> {
    state
        .iroh_relay
        .as_ref()
        .map(|relay| {
            relay
                .url
                .parse()
                .map_err(|_| Error::Usage(format!("invalid iroh relay in state: {}", relay.url)))
        })
        .transpose()
}

/// The certificate `relay set --iroh-pin-cert` pinned, for the iroh relay's TLS instead of the web roots.
fn pinned_ca(state: &State) -> Result<Option<CaTlsConfig>, Error> {
    let Some(hex) = state
        .iroh_relay
        .as_ref()
        .and_then(|relay| relay.pin_cert.as_deref())
    else {
        return Ok(None);
    };
    Ok(Some(CaTlsConfig::custom_roots([CertificateDer::from(
        hex::decode(hex)?,
    )])))
}

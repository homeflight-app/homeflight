//! Waking phones: this device's push identity and the `hf-push` keys its tokens are sealed to (wire §11).

pub(crate) mod answers;
pub(crate) mod ask;
pub(crate) mod incoming;
mod invite_watch;
mod notice;
pub(crate) mod refill;
pub(crate) mod registration;
pub(crate) mod small;
mod tell;
pub mod tokens;
mod two_taps;
mod wake;
mod watch;
mod ways;

use core::fmt;

pub use answers::open_wake_answer;

use hf_crypto::verify;
use hf_proto::common::{PublicKey, Verified};
use hf_proto::push::PushKeys;
use serde::{Deserialize, Serialize};

use crate::api::Core;
use crate::error::Error;
use crate::push_signer::SIGNER;
use crate::state::{self, Relay, Store};

/// How long a fetched key list is used (§8.13).
const KEPT: u64 = 3600;

/// How the platform's push service reaches this device. The token is personal data: no `Debug` of it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushIdentity {
    /// 1 APNs, 2 FCM.
    pub(crate) service: u64,
    pub(crate) token: String,
    /// The APNs topic or the FCM project.
    pub(crate) topic: String,
    pub(crate) sandbox: bool,
    /// The platform that set it (§3.3 key 4).
    pub(crate) platform: u64,
    /// The newest `issued` of a key list this device accepted (§11.1).
    pub(crate) keys_issued: u64,
}

impl fmt::Debug for PushIdentity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PushIdentity({}, ..)", self.service)
    }
}

/// The last key list, with the relay it came from and when.
#[derive(Default)]
pub(crate) struct Cache(tokio::sync::Mutex<Option<(String, u64, Verified<PushKeys>)>>);

/// The key a key list must be signed with. A debug build takes a dev relay's development signer, which
/// no release build holds.
fn signer(dev: bool) -> PublicKey {
    #[cfg(debug_assertions)]
    if dev {
        use hf_crypto::keys::{PushSigningKey, Signer};
        return PushSigningKey::from_seed(&[0x1d; 32]).public();
    }
    let _ = dev;
    SIGNER
}

/// The relay's `hf-push` keys, checked against the pinned signer and nothing else. The newest list
/// accepted is remembered for this device's push identity or, on a PC, with the registration of the
/// phone `registered`.
async fn keys(
    core: &Core,
    relay: &Relay,
    registered: Option<&str>,
) -> Result<Verified<PushKeys>, Error> {
    let pinned = signer(relay.dev);
    let now = state::now();
    let mut held = core.inner.push_keys.0.lock().await;
    if let Some((url, at, keys)) = held.as_ref()
        && *url == relay.url
        && now.saturating_sub(*at) < KEPT
    {
        return Ok(keys.clone());
    }
    let mut config = hf_transport_relay::RelayConfig::new(relay.url.clone(), relay.url.clone());
    config.dev = relay.dev;
    config.pinned_cert = relay.pin_cert.as_deref().map(hex::decode).transpose()?;
    let capabilities = hf_transport_relay::capabilities(config, None).await?;
    let _changes = core.inner.changes.lock().await;
    let mut state = core.inner.store.load()?;
    let newest = keys_issued(&mut state, registered).map_or(0, |newest| *newest);
    let keys = verify::push_keys(capabilities.push_keys, &pinned, newest)?;
    if keys.issued > newest
        && let Some(issued) = keys_issued(&mut state, registered)
    {
        *issued = keys.issued;
        core.inner.store.save(&state)?;
    }
    *held = Some((relay.url.clone(), now, keys.clone()));
    Ok(keys)
}

fn keys_issued<'a>(state: &'a mut state::State, registered: Option<&str>) -> Option<&'a mut u64> {
    let push = match registered {
        None => state.push.as_mut(),
        Some(peer) => {
            let device = state.devices.iter_mut().find(|d| d.identity == peer);
            device.and_then(|d| Some(&mut d.push_registration.as_mut()?.push))
        }
    };
    push.map(|p| &mut p.keys_issued)
}

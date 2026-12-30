//! The wake tokens a phone mints for itself (wire §11.2). No shell calls these.

use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::push::seal_wake_token;
use hf_identity::TokenPolicy;
use hf_proto::common::Id16;
use hf_proto::push::{WakeBody, WakeScope, WakeToken};

use super::PushIdentity;
use crate::api::{Core, device_of};
use crate::error::Error;
use crate::state::{self, Relay, State, Store};

/// A token that wakes this phone for one day, for the own device `peer`, whose relation is `relation`.
///
/// # Errors
/// `Usage` when `peer` is not an own device (any more), this device has no push identity or relay, or no
/// key to check the relay's keys with; `Relay` when the keys cannot be fetched; `Proto` when they do not
/// verify.
pub async fn mint_for(core: &Core, peer: &str, relation: Id16) -> Result<WakeToken, Error> {
    let state = core.inner.store.load()?;
    let now = state::now();
    let peer = device_of(peer);
    let active = state.trusted_device(peer).is_some();
    let expires = TokenPolicy::phone().wake_token_expires(now, active);
    let expires = expires.ok_or_else(|| Error::Usage("that device is not paired".into()))?;
    let mailbox = MailboxKey::from_seed(&state::seed(&state.mailbox)?).public();
    let scope = WakeScope::Relation {
        mailbox: mailbox_id(&mailbox),
        relation,
    };
    seal_own(core, &state, scope, now, expires).await
}

/// A token this phone gives only to a relay, in a watch that ends at `watch_expires`: at most 7 days.
///
/// # Errors
/// As [`mint_for`]; `Usage` for a watch that is over.
pub async fn mint_self(core: &Core, watch_expires: u64) -> Result<WakeToken, Error> {
    let state = core.inner.store.load()?;
    let now = state::now();
    let expires = TokenPolicy::phone().self_token_expires(now, watch_expires);
    let expires = expires.ok_or_else(|| Error::Usage("that watch is over".into()))?;
    seal_own(core, &state, WakeScope::SelfToken, now, expires).await
}

/// A token that wakes the phone of `push` through `relay`, minted and expiring at `times`;
/// `registered` names that phone on a PC that mints for it.
pub(super) async fn seal(
    core: &Core,
    push: &PushIdentity,
    relay: &Relay,
    registered: Option<&str>,
    scope: WakeScope,
    (now, expires): (u64, u64),
) -> Result<WakeToken, Error> {
    let keys = super::keys(core, relay, registered).await?;
    let body = WakeBody {
        service: push.service,
        push_token: push.token.clone(),
        topic: push.topic.clone(),
        environment: if push.sandbox { 2 } else { 1 },
        expires,
        minted: now,
        scope,
        ext: hf_proto::common::Ext::default(),
    };
    Ok(seal_wake_token(&keys, &body, now)?)
}

/// [`seal`] for this phone.
async fn seal_own(
    core: &Core,
    state: &State,
    scope: WakeScope,
    now: u64,
    expires: u64,
) -> Result<WakeToken, Error> {
    let push = state.push.as_ref();
    let push = push.ok_or_else(|| Error::Usage("this device has no push token".into()))?;
    let relay = state.relay.as_ref();
    let relay = relay.ok_or_else(|| Error::Usage("set a relay first".into()))?;
    seal(core, push, relay, None, scope, (now, expires)).await
}

//! The device a transfer goes to: its card, its prekey, its iroh node and the token it gave this device.

use hf_crypto::verify;
use hf_proto::common::Id16;
use hf_proto::common::Verified;
use hf_proto::identity::card::SignedCard;
use hf_proto::identity::prekey::{Prekey, SignedPrekey};

use crate::error::Error;
use crate::names;
use crate::state::{self, Device, State};

/// A paired device, read from its card.
#[derive(Debug, Clone)]
pub struct Peer {
    /// The name in its card, for the messages.
    pub name: String,
    /// Its current prekey (§3.2), checked.
    pub prekey: Verified<Prekey>,
    /// Its iroh node id (§3.3 key 9).
    pub node: [u8; 32],
    /// The token it uses to hear this device, hex-decoded (§8.2).
    pub token: [u8; 16],
}

/// The device `to` names, by name or by identity, with its card checked at `now`.
///
/// # Errors
/// `Usage` when there is no such device or it has no card yet; `Proto` when its card or prekey does not
/// verify; `Usage` for a token that is not 16 bytes of hex.
pub fn find(state: &State, to: &str, now: u64) -> Result<Peer, Error> {
    let device = resolve(&state.devices, to)?;
    if device.card.is_empty() {
        return Err(Error::Usage(format!(
            "no card was saved for {}; pair again",
            device.name
        )));
    }
    let card = SignedCard::decode(&hex::decode(&device.card)?)?;
    let mut peer = Peer::of_card(&card, state::token(&device.token)?, now)?;
    peer.name.clone_from(&device.name);
    if !device.prekey.is_empty() {
        let stored = SignedPrekey::decode(&hex::decode(&device.prekey)?)?;
        let stored = verify::prekey(stored, now)?;
        if stored.identity == peer.prekey.identity && stored.created > peer.prekey.created {
            peer.prekey = stored;
        }
    }
    Ok(peer)
}

impl Peer {
    /// The device of `card`, checked at `now`, which hears `token`.
    ///
    /// # Errors
    /// `Proto` when the card or its prekey does not verify.
    pub fn of_card(card: &SignedCard, token: [u8; 16], now: u64) -> Result<Peer, Error> {
        let card = verify::card(card.clone(), now)?;
        let prekey = verify::prekey(card.prekey.clone(), now)?;
        Ok(Peer {
            name: names::shown(&card.name),
            node: card.iroh.node_id,
            prekey,
            token,
        })
    }
}

/// The id of the folder `label` of the device `to`.
///
/// # Errors
/// As [`resolve`]; `Usage` when that device has no such folder.
pub fn folder(state: &State, to: &str, label: &str) -> Result<Id16, Error> {
    let device = resolve(&state.devices, to)?;
    let folder = device.folders.iter().find(|f| f.label == label);
    let folder = folder.ok_or_else(|| {
        let name = &device.name;
        Error::Usage(format!(
            "no folder `{label}` on {name}: see `hf-cli devices`"
        ))
    })?;
    let id = hex::decode(&folder.id)?.try_into();
    id.map_err(|_| Error::Usage(format!("invalid folder id: {}", folder.id)))
}

/// Resolves `to`: a unique identity prefix first when `to` is at least 16 hex digits, then an exact name.
///
/// # Errors
/// `Usage` when no device or more than one matches.
pub fn resolve<'a>(devices: &'a [Device], to: &str) -> Result<&'a Device, Error> {
    let prefix = to.to_ascii_lowercase();
    let by_identity: Vec<&Device> =
        if prefix.len() >= 16 && prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            devices
                .iter()
                .filter(|d| d.identity.to_ascii_lowercase().starts_with(&prefix))
                .collect()
        } else {
            Vec::new()
        };
    match by_identity.as_slice() {
        [one] => return Ok(one),
        [] => {}
        _ => {
            return Err(Error::Usage(format!(
                "`{to}` matches several devices by identity: use more digits"
            )));
        }
    }
    let by_name: Vec<&Device> = devices.iter().filter(|d| d.name == to).collect();
    match by_name.as_slice() {
        [one] => Ok(one),
        [] => Err(Error::Usage(format!(
            "no device `{to}`: see `hf-cli devices`"
        ))),
        _ => Err(Error::Usage(format!(
            "several devices are named `{to}`: use 16 or more digits of its identity (see `hf-cli devices`)"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(identity: &str, name: &str) -> Device {
        Device {
            identity: identity.into(),
            name: name.into(),
            platform: 1,
            card: String::new(),
            token: String::new(),
            issued: String::new(),
            prekey: String::new(),
            ..Device::default()
        }
    }

    #[test]
    fn eight_hex_digits_are_a_name() {
        let named = device(
            "1111000000000000000000000000000000000000000000000000000000000000",
            "deadbeef",
        );
        let prefixed = device(
            "deadbeef00000000000000000000000000000000000000000000000000000000",
            "luis",
        );
        let devices = [named, prefixed];
        let found = resolve(&devices, "deadbeef").map(|device| device.name.as_str());
        assert_eq!(found.ok(), Some("deadbeef"));
    }
}

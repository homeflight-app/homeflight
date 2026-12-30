//! The paired devices the state file keeps, own and people's, their folders and this device's prekeys.

use core::fmt;

use hf_proto::common::Id16;
use hf_proto::identity::card::SignedCard;
use serde::{Deserialize, Serialize};

use super::{Secret, State, Synced};
use crate::push::PushIdentity;

/// Whose device a pair is with (§9.5 key 4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PairKind {
    /// One of the user's own.
    #[default]
    Own,
    /// Another person's; also any kind a newer version wrote, which must never pass for an own one.
    #[serde(other)]
    Person,
}

/// Where a person this device invited may send files (§3.5 rule 1).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    /// One folder of this device; `None` for the inbox.
    pub folder: Option<Id16>,
}

/// One paired device, as `devices` shows it, with what sending to it needs.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Device {
    /// Its identity key, hex.
    pub identity: String,
    /// Whose it is; a state from before people could be paired holds only own devices.
    #[serde(default)]
    pub kind: PairKind,
    /// What a person this device invited may send to; `None` for an own device and for an inviter.
    #[serde(default)]
    pub grant: Option<Grant>,
    /// The name in its card; of a person, in the one the user paired with.
    pub name: String,
    /// Its platform (§3.3 key 4).
    pub platform: u64,
    /// Its signed card, hex: its prekey, iroh node and relay (§3.3).
    #[serde(default)]
    pub card: String,
    /// The token it gave this device to send it with, hex (§8.2).
    #[serde(default)]
    pub token: String,
    /// The token this device issued to it, hex (§8.2).
    pub issued: String,
    /// Its latest known signed prekey, hex, when a send fetched a newer one (§3.2).
    #[serde(default)]
    pub prekey: String,
    /// The folders it takes files into, as its newest list said.
    #[serde(default)]
    pub folders: Vec<RemoteFolder>,
    /// When it issued that list.
    #[serde(default)]
    pub folders_issued: u64,
    /// When this device issued the newest list of its own folders that reached it.
    #[serde(default)]
    pub folders_told: u64,
    /// When this device issued the newest list of its folders that it `ack`ed.
    #[serde(default)]
    pub folders_confirmed: u64,
    /// The `seq` of this device's newest card that reached it.
    #[serde(default)]
    pub card_told: u64,
    /// The `seq` of this device's newest card that it `ack`ed.
    #[serde(default)]
    pub card_confirmed: u64,
    /// When it was last paired, Unix seconds; 0 when it was before this was kept.
    #[serde(default)]
    pub paired: u64,
    /// What the user calls it here; empty for `name`.
    #[serde(default)]
    pub label: String,
    /// When something was last sent to it, Unix seconds.
    #[serde(default)]
    pub last_used: u64,
    /// The relation id agreed at pairing, hex (§9.5 key 5): what a wake token for it names.
    #[serde(default)]
    pub relation: String,
    /// The tokens it gave this device to wake it with, newest first.
    #[serde(default)]
    pub wake_tokens: Vec<StoredWakeToken>,
    /// Its wake tokens minted before this, Unix seconds, are of a push token it took back: one said again by who
    /// kept it is not taken.
    #[serde(default)]
    pub wake_from: u64,
    /// When the tokens last handed to it expire, Unix seconds; 0 if it got none.
    #[serde(default)]
    pub wake_sent: u64,
    /// This phone's own wake token in its watches on this device (§8.7): kept, so that a watch posted
    /// again replaces the one before.
    #[serde(default)]
    pub watch_token: Option<StoredWakeToken>,
    /// On a PC, the newest `push-registration` of this phone.
    #[serde(default)]
    pub push_registration: Option<Registration>,
    /// On a phone, the `issued` of the newest `push-registration` that reached this PC.
    #[serde(default)]
    pub registered: u64,
    /// A person whose sends need no question: one this device invited, or whose first send the user accepted.
    #[serde(default)]
    pub accepted: bool,
    /// A person's directory in the inbox: of the name in their card at pairing, or of the one the user gave them.
    #[serde(default)]
    pub inbox_dir: String,
    /// Those it was before: what had begun to arrive in one ends there.
    #[serde(default)]
    pub old_inbox_dirs: Vec<String>,
    /// It removed this device: nothing goes to it or is taken from it, until the user removes it too.
    #[serde(default)]
    pub ended_by_peer: bool,
    /// Of a person: orders what the own PCs are told of the relation; 0 while never shared.
    #[serde(default)]
    pub sync_counter: u64,
    /// Of an own PC: what it acknowledged of each relation.
    #[serde(default)]
    pub synced: Synced,
    /// Of a person: the last `guardians` they sent, hex.
    #[serde(default)]
    pub guardians: Secret,
    /// Of a person, on a phone: the last `guardians` sent to them, hex.
    #[serde(default)]
    pub guardians_sent: Secret,
    /// When that one left, Unix seconds.
    #[serde(default)]
    pub guardians_at: u64,
    /// Of a person: the tokens issued before `issued`, still taken from them (§3.5 rule 6).
    #[serde(default)]
    pub old_issued: Vec<OldToken>,
    /// Of a person: the number of the rotation that made `issued`; 0 for the one of the pairing.
    #[serde(default)]
    pub issued_number: u64,
    /// Of a person: the number of the last rotation they showed they have.
    #[serde(default)]
    pub rotate_acked: u64,
    /// Of a person: how many times their phone was rung for that rotation.
    #[serde(default)]
    pub rotate_rings: u8,
    /// Of a person: when it last was, Unix seconds.
    #[serde(default)]
    pub rotate_rung: u64,
    /// Of a person: the number of the rotation that made `token`.
    #[serde(default)]
    pub token_number: u64,
    /// The pair both users said yes to while this one was there. It takes its place once the other side
    /// tags something with its token: until then the last message of the pairing may not have reached them.
    #[serde(default)]
    pub next: Option<Box<Device>>,
}

/// A relation this device ended, kept to tell the other side and the user's computers (§3.5 rule 3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ending {
    /// The relation id.
    pub relation: Id16,
    /// The person's identity, hex.
    pub identity: String,
    /// The name in their card.
    pub name: String,
    /// Their signed card, hex.
    pub card: Secret,
    /// Their latest known signed prekey, hex.
    pub prekey: String,
    /// The token they gave this device, hex; empty once `revoked` left or when none is due.
    pub token: Secret,
    /// Orders what is said of the relation to the user's computers.
    pub counter: u64,
    /// When it ended, Unix seconds.
    pub at: u64,
    /// It was with one of the user's own devices.
    #[serde(default)]
    pub own: bool,
}

/// How long the other side is told that a relation ended: it may be off for weeks, and until it knows, what it
/// sends waits for nothing.
const TELL: u64 = 30 * 24 * 3600;

impl Ending {
    /// Until when the other side is told of it.
    pub(crate) fn told_until(&self) -> u64 {
        self.at.saturating_add(TELL)
    }
}

/// What a phone's `push-registration` (§7.2 type 14) lets a PC mint wake tokens with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registration {
    /// The phone's push token and fields; `keys_issued` is that of the keys of `relay`.
    pub(crate) push: PushIdentity,
    /// Its mailbox at `relay`, hex.
    pub mailbox: String,
    /// The relay's URL.
    pub relay: String,
    /// When the phone made it, Unix seconds: the newest one wins.
    pub issued: u64,
    /// When it stops counting, Unix seconds.
    pub valid_until: u64,
}

/// A token this device issued before the one it has now.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OldToken {
    /// The token, hex.
    pub token: Secret,
    /// Until when it is taken, Unix seconds.
    pub until: u64,
    /// The newer one was used: its hash is served no more.
    pub retired: bool,
}

impl Device {
    /// The user's label, else its `name`.
    #[must_use]
    pub(crate) fn shown_name(&self) -> &str {
        match self.label.as_str() {
            "" => &self.name,
            label => label,
        }
    }

    /// What it is shown as: its platform, or an Android tablet when its card says so.
    pub(crate) fn shown_platform(&self) -> u64 {
        let card = hex::decode(&self.card).ok();
        let card = card.and_then(|bytes| SignedCard::decode(&bytes).ok());
        card.map_or(self.platform, |card| card.unverified().shown_platform())
    }

    /// The tokens it may tag what it sends this device with: the one issued, then those before it.
    pub(crate) fn heard_tokens(&self, now: u64) -> Vec<[u8; 16]> {
        self.tokens(now, |_| true)
    }

    /// The pair that `token` is of: this one, or the one to take its place.
    pub(crate) fn of_token(&self, token: &[u8; 16]) -> &Device {
        let next = self.next.as_deref();
        let next = next.filter(|n| super::token(&n.issued).is_ok_and(|t| t == *token));
        next.unwrap_or(self)
    }

    /// Has the wake tokens minted before `at`, by its clock, refused from now on. With that clock ahead it would
    /// refuse the good ones for as long, so it is `now` at most.
    pub(crate) fn woken_from(&mut self, at: u64, now: u64) {
        self.wake_from = at.min(now);
    }

    /// The tokens whose hashes are served: it may ask and put with them.
    /// Not one before: a removed PC may have it (§3.5 rule 6).
    pub(crate) fn registered_tokens(&self) -> Vec<[u8; 16]> {
        let next = self.next.iter().map(|next| &next.issued);
        let all = std::iter::once(&self.issued).chain(next);
        all.filter_map(|t| super::token(t).ok()).collect()
    }

    /// The tokens it may still know, for what is said to itself over the direct path.
    #[cfg(any(test, feature = "iroh"))]
    pub(crate) fn known_tokens(&self, now: u64) -> Vec<[u8; 16]> {
        self.tokens(now, |old| !old.retired)
    }

    fn tokens(&self, now: u64, also: impl Fn(&OldToken) -> bool) -> Vec<[u8; 16]> {
        let olds = self.old_issued.iter();
        let olds = olds.filter(|old| now < old.until && also(old));
        let next = self.next.iter().map(|next| next.issued.as_str());
        let all = std::iter::once(self.issued.as_str()).chain(next);
        let all = all.chain(olds.map(|o| o.token.as_str()));
        all.filter_map(|t| super::token(t).ok()).collect()
    }

    /// Whether it is one of the user's own.
    #[must_use]
    pub fn is_own(&self) -> bool {
        self.kind == PairKind::Own
    }
}

impl State {
    /// The user's own devices, but one that removed this one. Whatever is only theirs (folders, holds, wake tokens, acting without
    /// asking) starts here and not from [`State::devices`], which has people too.
    pub fn own_devices(&self) -> impl Iterator<Item = &Device> {
        self.devices
            .iter()
            .filter(|d| d.is_own() && !d.ended_by_peer)
    }

    /// The own device with this identity, hex.
    #[must_use]
    pub fn own_device(&self, identity: &str) -> Option<&Device> {
        self.own_devices().find(|d| d.identity == identity)
    }

    /// The devices that may wake this one and be woken by it (§3.5): own ones and accepted people.
    pub fn trusted_devices(&self) -> impl Iterator<Item = &Device> {
        let trusted = |d: &&Device| !d.ended_by_peer && (d.is_own() || d.accepted);
        self.devices.iter().filter(trusted)
    }

    /// The trusted device with this identity, hex.
    #[must_use]
    pub fn trusted_device(&self, identity: &str) -> Option<&Device> {
        self.trusted_devices().find(|d| d.identity == identity)
    }
}

/// A wake token of a paired device (§11.2). It is that device's secret: no `Debug` of it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredWakeToken {
    /// The encoded `wake-token`, hex.
    pub bytes: String,
    /// When it expires, Unix seconds.
    pub expires: u64,
}

impl fmt::Debug for StoredWakeToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "StoredWakeToken(.., {})", self.expires)
    }
}

/// A folder of a paired device.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteFolder {
    /// 16 bytes, hex.
    pub id: String,
    /// What its user calls it.
    pub label: String,
}

/// One prekey this device made: its `created` and the `age::pq` secret (§3.2).
#[derive(Clone, Serialize, Deserialize)]
pub struct PrekeyEntry {
    /// When the prekey was created, Unix seconds.
    pub created: u64,
    /// The `age::pq` secret.
    pub secret: String,
}

/// By hand, so that no log gets a key.
impl fmt::Debug for super::State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("State(..)")
    }
}

impl fmt::Debug for Device {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Device({:?}, ..)", self.name)
    }
}

impl fmt::Debug for PrekeyEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PrekeyEntry({}, ..)", self.created)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::State;
    use super::{Device, PrekeyEntry};

    #[test]
    fn no_debug_shows_a_key() {
        let key = || "5ec2e7".to_owned();
        let state = State {
            identity: key(),
            mailbox: key(),
            node: key(),
            prekeys: vec![PrekeyEntry {
                created: 1,
                secret: key(),
            }],
            devices: vec![Device {
                token: key(),
                issued: key(),
                ..Device::default()
            }],
            ..State::default()
        };
        let shown = format!("{state:?} {:?} {:?}", state.prekeys, state.devices);
        assert!(!shown.contains(&key()), "{shown}");
    }

    /// 0.1.0 kept when the user last refused a person.
    #[test]
    fn a_device_kept_with_a_field_that_is_gone_still_loads() {
        let mut kept = serde_json::to_value(Device::default()).unwrap();
        kept["refused"] = 1_790_000_000.into();
        kept["name"] = "Ana".into();
        let device: Device = serde_json::from_value(kept).unwrap();
        assert_eq!(device.name, "Ana");
    }
}

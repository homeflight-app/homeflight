//! Reading a push as it arrives (wire §11.4). Anyone who can send a push writes these bytes. No lock,
//! no network and nothing written: a phone's notification extension runs this while the app is open.

use std::sync::Arc;

use hf_crypto::envelope::{Opener, PrekeySecret, TagKey};
use hf_crypto::ids::device_id;
use hf_crypto::keys::Signer;
use hf_delivery::SendState;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::control::Control;
use hf_proto::envelope::header::Head;
use hf_proto::envelope::manifest::KIND_CONTROL;

use super::two_taps;
use crate::api::{Direction, PushShown, device_of};
use crate::guardian::guardian_card;
use crate::history::{History, finished};
use crate::replies::kept;
use crate::state::{self, Device, FileStore, Home, State, Store};
use crate::vault::KeyVault;

/// The longest notice (§11.4).
pub(crate) const NOTICE_MAX: usize = 2700;

/// What `payload` shows at `now`, on the device whose state `store` reads.
pub(crate) fn shown(
    store: &FileStore,
    vault: Arc<dyn KeyVault>,
    payload: &[u8],
    now: u64,
) -> PushShown {
    notice(store, vault, payload, now).map_or(PushShown::Fixed, |read| read.shown)
}

/// A notice that may be shown.
pub(crate) struct Announced {
    pub(crate) shown: PushShown,
    /// The two-tap send that it, a watch's, says can be delivered now.
    ready: Option<Id16>,
    pub(crate) transfer: Id16,
    /// Whose transfer it is.
    pub(crate) sender: PublicKey,
    /// Of what a guardian holds: the name this device lists `sender` with, empty when it is not to be named.
    pub(crate) held: Option<String>,
}

/// What `payload` announces.
pub(crate) fn announced(
    store: &FileStore,
    vault: Arc<dyn KeyVault>,
    payload: &[u8],
    now: u64,
) -> Option<Announced> {
    notice(store, vault, payload, now)
}

/// The two-tap send that `payload`, a watch's notice, says can be delivered now.
pub(super) fn ready(
    store: &FileStore,
    vault: Arc<dyn KeyVault>,
    payload: &[u8],
    now: u64,
) -> Option<Id16> {
    notice(store, vault, payload, now)?.ready
}

/// The keys of the sender tag (§4.2) of `sender`, a trusted device or this one, and its listed name.
fn known(state: &State, own: &PublicKey, sender: &PublicKey) -> Option<(Vec<[u8; 16]>, String)> {
    if sender == own {
        // An unset token must never be one that a sender can guess.
        let token = state::token(&state.self_token).ok()?;
        // Who it is about is in its transfer.
        return (token != [0; 16]).then(|| (vec![token], String::new()));
    }
    let identity = hex::encode(sender);
    let device = state.trusted_device(&identity)?;
    Some((device.heard_tokens(state::now()), name_of(device)))
}

/// The notice in `head` opened with the tag of its sender, and that one's listed name.
fn open_notice<'a>(
    state: &State,
    head: &Head,
    prekey: &'a PrekeySecret,
    own: &PublicKey,
    now: u64,
) -> Option<(Opener<'a>, Option<String>)> {
    // One rotated since may be what tags it (§3.5 rule 6).
    let (mut nth, mut from) = (0, None);
    loop {
        let mut more = false;
        let tried = Opener::open(head, prekey, &device_id(own), now, |manifest| {
            if manifest.kind != KIND_CONTROL {
                return None;
            }
            let (tokens, name) = known(state, own, &manifest.sender)?;
            more = tokens.len() > nth + 1;
            from = Some(name);
            Some(TagKey::Token(*tokens.get(nth)?))
        });
        match tried {
            Ok(opener) => return Some((opener, from)),
            Err(_) if more => nth += 1,
            Err(_) => return None,
        }
    }
}

/// The name of the device a waiting send goes to, for a watch's notice, read and nothing written.
fn watched(store: &FileStore, vault: Arc<dyn KeyVault>, state: &State, id: &str) -> Option<String> {
    let mut history = History::open(&store.dir, vault, state.settings, true).ok()?;
    let records = history.list(state::now());
    let send = records.iter().find(|r| {
        r.id == id
            && r.direction == Direction::Sent
            && !finished(&r.state)
            && !matches!(r.state, SendState::HeldBy(_))
    })?;
    let identity = device_of(&send.peer);
    state
        .devices
        .iter()
        .find(|d| d.identity == identity)
        .map(name_of)
}

/// What the inviter typed for the invitation that the notice of a pair watch names, while it waits.
fn invited(store: &FileStore, state: &State, transfer: &Id16, now: u64) -> Option<String> {
    let (id, rest) = transfer.split_at(8);
    if rest != [0; 8] {
        return None;
    }
    let id = hex::encode(id);
    let home = Home {
        dir: store.dir.clone(),
        store: store.clone(),
    };
    let used = home.used();
    let kept = state.invitations.iter().find(|i| i.id == id)?;
    (kept.shown && kept.live(now, &used)).then(|| kept.name_hint.to_string())
}

/// The name this device lists `device` with.
fn name_of(device: &Device) -> String {
    device.shown_name().to_owned()
}

/// `None` for anything but a `wake-notice` that may be shown; only it reads the home.
fn notice(
    store: &FileStore,
    vault: Arc<dyn KeyVault>,
    payload: &[u8],
    now: u64,
) -> Option<Announced> {
    // Without the sealed state, `load` would migrate an old one, which writes.
    if payload.len() > NOTICE_MAX || !store.dir.join("state.sealed").is_file() {
        return None;
    }
    let state = store.load().ok()?;
    state.relay.as_ref()?;
    let head = Head::receive(payload).ok()?;
    let ring = state::prekey_ring(&state).ok()?;
    let created = head.header.prekey_created;
    let (_, prekey) = ring.iter().find(|(c, _)| *c == created)?;
    let own = state::identity_key(&state).ok()?.public();
    let (opener, from) = open_notice(&state, &head, prekey, &own, now)?;
    let manifest = opener.manifest();
    // A push gets none of the 48 hours of grace of §4.6 step 6.
    if now > manifest.expires {
        return None;
    }
    let Control::WakeNotice(wake) = Control::decode(manifest.control.as_deref()?).ok()? else {
        return None;
    };
    let of = held_of(&state, &manifest.sender, wake.sender);
    let sender = of.as_ref().map_or(manifest.sender, |(sender, _)| *sender);
    let announced = |shown, ready, held| Announced {
        shown,
        ready,
        transfer: wake.transfer,
        sender,
        held,
    };
    // Read only, so a notice is shown again until it expires if its transfer was never received.
    let mut done = kept(&store.dir).ok()?.into_iter();
    if done.any(|f| f.transfer == wake.transfer && f.sender == sender) {
        return None;
    }
    // A watch's notice, from this device: it names the other side, and nothing is to be fetched.
    let watch = manifest.sender == own;
    // No send has no files: this is a pair watch's.
    if watch && wake.files == 0 {
        let name = invited(store, &state, &wake.transfer, now)?;
        let shown = PushShown::Invitation { name };
        return Some(announced(shown, None, None));
    }
    let from = if watch {
        watched(store, vault, &state, &hex::encode(wake.transfer))?
    } else {
        from?
    };
    let name = of.map(|(_, name)| name);
    let told = name.as_ref().map(|name| told(name, wake.files));
    let (from, count) = told.unwrap_or((from, wake.files));
    let ready = watch && two_taps::is_two_taps(&store.dir, &hex::encode(wake.transfer));
    let shown = PushShown::Notice {
        from,
        count,
        bytes: wake.bytes,
        fetch: !watch && wake.fetch == 2,
        tap: ready || (!watch && wake.fetch == 4),
        mine: watch,
        photos: wake
            .media_type
            .as_deref()
            .is_some_and(|media| media.starts_with("image/")),
    };
    Some(announced(shown, ready.then_some(wake.transfer), name))
}

/// Who and how many files the notice of a hold says. A guardian does not know how many it holds: a note,
/// which counts none, is of its sender by `name`; of the rest nobody is named, as the apps would say a
/// count with the name.
fn told(name: &str, files: u64) -> (String, u64) {
    if files == 0 && !name.is_empty() {
        (name.to_owned(), 0)
    } else {
        (String::new(), 1)
    }
}

/// Whose transfer a notice of `signer` is about, and the name to show, when it says that it is `of` another:
/// only an own device is believed, and only a guardian names anybody. From a person that key counts for
/// nothing, and the notice is of who signed it.
fn held_of(
    state: &State,
    signer: &PublicKey,
    of: Option<PublicKey>,
) -> Option<(PublicKey, String)> {
    let of = of?;
    let guardian = state.own_device(&hex::encode(signer))?;
    let known = state.trusted_device(&hex::encode(of));
    let known = known.filter(|_| guardian_card(guardian).is_some());
    Some((of, known.map(name_of).unwrap_or_default()))
}

//! The `wake-notice` a sleeping phone gets (§7.2 type 13).

use hf_crypto::envelope::{Seal, TagKey, seal_control};
use hf_proto::common::{Ext, Id16, PublicKey};
use hf_proto::control::WakeNotice;
use hf_proto::limits::PUSH_NOTICE_MAX;

use crate::api::Core;
use crate::error::Error;
use crate::peer::{self, Peer};
use crate::state::{self, State};

/// How long the notice's envelope lasts.
const NOTICE_LIFE: u64 = 24 * 3600;

/// The media type of the first of `names` when all are images, by their extensions.
fn images(names: &[String]) -> Option<&'static str> {
    let types: Option<Vec<_>> = names.iter().map(|name| image(name)).collect();
    types?.first().copied()
}

fn image(name: &str) -> Option<&'static str> {
    let (_, extension) = name.rsplit_once('.')?;
    Some(match extension.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "heic" | "heif" => "image/heic",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        _ => return None,
    })
}

/// What a notice says is coming; nothing when only the app is to look.
#[derive(Default)]
pub(super) struct Said {
    files: u64,
    bytes: u64,
    media: Option<String>,
    /// Who signed what is held here for another: the peer then comes with that one's token.
    held: Option<PublicKey>,
}

impl Core {
    /// The [`Said`] of the listed send `id`.
    pub(super) fn said_of(&self, id: Id16) -> Result<Said, Error> {
        let listed = hex::encode(id);
        let mut records = self.history().list(state::now()).into_iter();
        if let Some(record) = records.find(|r| r.id == listed) {
            return Ok(Said {
                files: record.names.len() as u64,
                bytes: record.bytes,
                media: images(&record.names).map(str::to_owned),
                held: None,
            });
        }
        // What a guardian holds is sealed to the phone. A note is all in its head; of the rest, there is a
        // file at least.
        let hold = crate::guardian::instructions(self, id)
            .ok_or_else(|| Error::Usage("the send is not listed".into()))?;
        Ok(Said {
            files: u64::from(hold.objects > 1),
            bytes: hold.total_bytes,
            media: None,
            held: Some(hold.sender),
        })
    }
}

/// The kind-2 head with the `wake-notice` of `id`, sealed to `peer`, at most
/// [`PUSH_NOTICE_MAX`] bytes: the media type is left out when it does not fit.
pub(super) fn notice(
    state: &State,
    peer: &Peer,
    id: Id16,
    fetch: u64,
    said: &Said,
) -> Result<Vec<u8>, Error> {
    let now = state::now();
    let own;
    let mut peer = peer;
    if said.held.is_some() {
        // A notice of this device carries its own token.
        own = peer::find(state, &hex::encode(peer.prekey.identity), now)?;
        peer = &own;
    }
    let mut notice = WakeNotice {
        transfer: id,
        files: said.files,
        bytes: said.bytes,
        fetch,
        media_type: said.media.clone(),
        sender: said.held,
        ext: Ext::default(),
    };
    let key = state::identity_key(state)?;
    let seal = Seal {
        key: &key,
        to: &peer.prekey,
        tag_key: TagKey::Token(peer.token),
        created: now,
        expires: now + NOTICE_LIFE,
    };
    let head = seal_control(&seal, notice.encode())?.head;
    if head.len() as u64 <= PUSH_NOTICE_MAX || notice.media_type.take().is_none() {
        return Ok(head);
    }
    Ok(seal_control(&seal, notice.encode())?.head)
}

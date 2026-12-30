//! `send`: files sealed into an envelope and pushed to a paired device over iroh (path 1), or
//! resumed with `--resume <tid>` from the transfer kept in `<home>/outgoing/`.
//!
//! The sealer emits each chunk object while it reads the files, but the head (object 0) only at the end and
//! the receiver needs it before any chunk. So the objects wait in the transfer's spool, and go out afterwards:
//! head first, then the chunks in order, one object of at most [`CHUNK_OBJECT_MAX`] in memory at a time.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hf_crypto::envelope::{FileMeta, Seal, Sealer, TagKey};
use hf_crypto::kdf::signed_hash;
use hf_proto::common::{Id16, Verified};
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::{FILES_PER_TRANSFER, MAX_WAIT, PREKEY_AGE_MAX};
use serde_json::json;

use crate::error::Error;
use crate::outgoing::{self, Spool};
use crate::partial;
use crate::peer;
use crate::pipe;
use crate::push::ask::{self, Asked};
use crate::renew;
use crate::report::Report;
use crate::route::{self, Patience, Route, SendPlan};
use crate::service::links::{Links, Own};
use crate::source_file::FileSource;
use crate::state::{self, Home, State, Store};

/// The three ways to send files.
#[derive(Debug, Clone, Copy)]
pub enum Via {
    /// iroh first, then the mailbox pipe if it fails.
    Auto,
    /// iroh only.
    Direct,
    /// The relay's mailbox pipe only.
    Relay,
}

/// What a send asks for: the files, the device, the way and where to go on.
pub struct SendRequest {
    /// The files to send.
    pub paths: Vec<PathBuf>,
    /// The name or identity of the device to send it to.
    pub to: Option<String>,
    /// The label of a folder of that device.
    pub folder: Option<String>,
    /// The way the objects leave.
    pub via: Via,
    /// A stored transfer to go on with, by its id.
    pub resume: Option<String>,
    /// Seconds without a new object before giving up (0 = one round).
    pub retry_for: u64,
}

/// Bytes off the file per call of the sealer.
const PIECE: usize = 64 * 1024;

/// Until when an envelope sealed at `now` for `peer` can be taken: 7 days, or less when its prekey
/// reaches 14 days before.
pub(crate) fn expires(peer: &peer::Peer, now: u64) -> u64 {
    (now + MAX_WAIT).min(peer.prekey.created.saturating_add(PREKEY_AGE_MAX))
}

/// `send <path>... --to <device> [--via auto|direct|relay]` or `send --resume <tid>`.
///
/// # Errors
/// `Usage` for the arguments or the state; `Proto` for the file or the envelope; `Iroh` for the transport;
/// `Relay` for the pipe; `Io` for the file and the stored transfer.
pub async fn send(home: &Home, report: &dyn Report, request: SendRequest) -> Result<(), Error> {
    let SendRequest {
        paths,
        to,
        via,
        folder,
        resume,
        retry_for,
    } = request;
    let patience = Patience {
        retry_for: Duration::from_secs(retry_for),
    };
    if let Some(id) = resume {
        return resume_send(home, report, &id, &via, patience).await;
    }
    // Not before a resume: an expired send must be told to be sent again, not found gone.
    outgoing::prune(home, state::now());
    let to = to.ok_or_else(|| Error::Usage("missing `--to` or `--resume`".into()))?;
    let mut state = home.prepare()?;
    let now = state::now();
    let mut peer = peer::find(&state, &to, now)?;
    let folder = folder.map(|label| peer::folder(&state, &to, &label));
    let folder = folder.transpose()?;
    let own = Own::open(&state, via).await?;
    let links = own.wire.links().await.ok();
    let asked = Asked::default();
    let fresh = fresh_prekey(&state, &peer, links, &asked, now).await?;
    if keep_prekey(&mut state, &mut peer, fresh) {
        home.store.save(&state)?;
    }
    let files: Vec<FileSource> = paths.into_iter().map(FileSource::Path).collect();
    let watch = Watch {
        listed: &|_, _, _| {},
        stopped: &|| false,
    };
    let (transfer, mut spool) = seal(home, &state, &peer, folder, &files, now, &watch)?;
    let plan = plan(patience, &own);
    let route =
        route::push_transfer(&via, &state, &peer, transfer, &mut spool, report, plan).await?;
    own.close().await;
    done(spool, report, &peer.name, route);
    Ok(())
}

fn plan(patience: Patience, own: &Own) -> SendPlan {
    SendPlan {
        patience,
        wire: own.wire.clone(),
        replies: own.replies.resubscribe(),
    }
}

/// What the caller of [`seal`] hears and says while it runs.
pub(crate) struct Watch<'a> {
    /// The send has its id, names and size, and is about to read.
    pub(crate) listed: &'a dyn Fn(Id16, Vec<String>, u64),
    /// Whether to stop waiting for a stream.
    pub(crate) stopped: &'a dyn Fn() -> bool,
}

/// Seals the `files` for `peer` into a new transfer's spool, asking for its `folder`.
pub(crate) fn seal(
    home: &Home,
    state: &State,
    peer: &peer::Peer,
    folder: Option<Id16>,
    files: &[FileSource],
    now: u64,
    watch: &Watch<'_>,
) -> Result<(Id16, Spool), Error> {
    let metas = metas_of(files)?;
    let name = metas[0].name.clone();
    let sizes = metas.iter().map(|meta| meta.size);
    let size = sizes.fold(0, u64::saturating_add);
    let sizes: Vec<u64> = metas.iter().map(|meta| meta.size).collect();
    let names = metas.iter().map(|meta| meta.name.clone()).collect();
    let expires = expires(peer, now);
    let key = state::identity_key(state)?;
    let sealer = Sealer::files(
        Seal {
            key: &key,
            to: &peer.prekey,
            tag_key: TagKey::Token(peer.token),
            created: now,
            expires,
        },
        metas,
        folder,
    )?;
    let transfer = sealer.transfer_id();
    let mut spool = Spool::create(
        home,
        transfer,
        &name,
        size,
        &hex::encode(peer.prekey.identity),
        now,
        expires,
    )?;
    spool.set_files(sizes.len() as u64);
    (watch.listed)(transfer, names, size);
    if let Err(error) = store(files, &sizes, sealer, &mut spool, watch.stopped) {
        spool.remove()?;
        return Err(error);
    }
    Ok((transfer, spool))
}

/// `peer`'s prekey, or a fresher one fetched from the peer, by either way, when that one cannot last a whole
/// envelope. It may take 10 s, and saves nothing: [`keep_prekey`] does.
pub(crate) async fn fresh_prekey(
    state: &state::State,
    peer: &peer::Peer,
    links: Option<Arc<Links>>,
    asked: &Asked,
    now: u64,
) -> Result<Verified<Prekey>, Error> {
    let target = pipe::target(state, &peer.prekey.identity, peer.token)?;
    let relay = links.as_ref().and_then(|links| links.pipe_to(&target));
    let direct = links.and_then(|links| links.iroh());
    let by_relay = async {
        let (name, held) = (&peer.name, &peer.prekey);
        match renew::fresh_prekey(name, &target, held, relay.as_ref(), now).await {
            Ok(fresh) => Ok(fresh),
            // A sleeping phone: the PCs of its owner may hold a newer one.
            Err(offline) => ask::prekey(asked, state, peer, now).await.ok_or(offline),
        }
    };
    let direct = direct.as_ref();
    renew::renewed(direct, state, peer, &peer.prekey, now, by_relay).await
}

/// Puts `fresh` in `peer` and in its device of `state`, to be saved; `false` when it is no newer.
pub(crate) fn keep_prekey(
    state: &mut state::State,
    peer: &mut peer::Peer,
    fresh: Verified<Prekey>,
) -> bool {
    if fresh.created <= peer.prekey.created {
        return false;
    }
    let identity = hex::encode(fresh.identity);
    if let Some(device) = state.devices.iter_mut().find(|d| d.identity == identity) {
        device.prekey = hex::encode(fresh.signed().encode());
    }
    peer.prekey = fresh;
    true
}

/// Goes on with a stored transfer, if its envelope has not expired.
async fn resume_send(
    home: &Home,
    report: &dyn Report,
    id: &str,
    via: &Via,
    patience: Patience,
) -> Result<(), Error> {
    let transfer = parse_tid(id)?;
    let state = home.prepare()?;
    let now = state::now();
    let mut spool = Spool::open(home, transfer)?;
    if now >= spool.expires() {
        return Err(Error::Usage(format!(
            "send {} expired: send it again",
            spool.name()
        )));
    }
    let peer = peer::find(&state, spool.device(), now)?;
    let own = Own::open(&state, *via).await?;
    let plan = plan(patience, &own);
    let route =
        route::push_transfer(via, &state, &peer, transfer, &mut spool, report, plan).await?;
    own.close().await;
    done(spool, report, &peer.name, route);
    Ok(())
}

/// The 16 bytes of a transfer id, hex.
fn parse_tid(id: &str) -> Result<Id16, Error> {
    let bytes = hex::decode(id)?;
    bytes
        .as_slice()
        .try_into()
        .map_err(|_| Error::Usage(format!("invalid send id: {id}")))
}

/// Deletes the transfer folder and reports what went out.
fn done(spool: Spool, report: &dyn Report, peer_name: &str, route: Route) {
    let name = spool.name().to_owned();
    let files = spool.files();
    let size = spool.size();
    // It arrived all the same: whoever is told of an error sends it again.
    if let Err(e) = spool.remove() {
        report.say(&format!("the stored send stays on disk for now: {e}"));
    }
    let text = if files > 1 {
        format!("sent {files} files to {peer_name}")
    } else {
        format!("{name} sent to {peer_name}")
    };
    report.result(
        &json!({"sent": name, "files": files, "bytes": size, "path": route.name, "confirmed": true}),
        &format!("{text}: {size} bytes, {}", route.text),
    );
}

/// Seals the files into the spool and stores what resuming and confirming need.
fn store(
    files: &[FileSource],
    sizes: &[u64],
    sealer: Sealer<'_>,
    spool: &mut Spool,
    stopped: &dyn Fn() -> bool,
) -> Result<(), Error> {
    let envelope = draw(files, sizes, sealer, spool, stopped)?;
    spool.set_manifest_hash(signed_hash(&envelope.manifest));
    spool.set_head(envelope.head)
}

/// Runs the files, one after another, through the sealer, spooling its chunk objects, and returns
/// the head.
fn draw(
    files: &[FileSource],
    sizes: &[u64],
    mut sealer: Sealer<'_>,
    spool: &mut Spool,
    stopped: &dyn Fn() -> bool,
) -> Result<hf_crypto::envelope::Sealed, Error> {
    let mut buf = vec![0u8; PIECE];
    for (source, &size) in files.iter().zip(sizes) {
        let mut file = source.open(stopped)?;
        let mut read = 0;
        loop {
            // The error a stream gave comes back as it was.
            let n = file
                .read(&mut buf)
                .map_err(|e| e.downcast::<Error>().unwrap_or_else(Error::Io))?;
            read += n as u64;
            // A stream may never end: it is left as soon as it gives more than it said.
            if n == 0 || read > size {
                break;
            }
            sealer.write(&buf[..n], &mut |index, bytes| spool.put(index, bytes))?;
        }
        // The sealer only counts the total: one file grown and another shrunk would pass it.
        if read != size {
            return Err(Error::Usage(format!(
                "{} changed while it was read",
                source.meta()?.name
            )));
        }
    }
    Ok(sealer.finish(&mut |index, bytes| spool.put(index, bytes))?)
}

/// What the manifest says about the files, each under its own name.
fn metas_of(files: &[FileSource]) -> Result<Vec<FileMeta>, Error> {
    if files.is_empty() || files.len() as u64 > FILES_PER_TRANSFER {
        return Err(Error::Usage(format!(
            "a send takes 1 to {FILES_PER_TRANSFER} files"
        )));
    }
    let mut taken = HashSet::new();
    files
        .iter()
        .map(|file| {
            let mut meta = file.meta()?;
            meta.name = free_name(&taken, &meta.name);
            taken.insert(meta.name.clone());
            Ok(meta)
        })
        .collect()
}

/// `name`, or `stem (2).ext`… when an earlier file of the send has it.
fn free_name(taken: &HashSet<String>, name: &str) -> String {
    let (stem, ext) = partial::split(name);
    let mut free = name.to_owned();
    let mut n = 2;
    while taken.contains(&free) {
        free = partial::unique_name(stem, ext, n);
        n += 1;
    }
    free
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    struct Told(AtomicBool);

    impl Report for Told {
        fn say(&self, _: &str) {}
        fn result(&self, _: &serde_json::Value, _: &str) {
            self.0.store(true, Ordering::Relaxed);
        }
    }

    #[test]
    fn a_confirmed_send_is_no_error_when_its_spool_stays() {
        let tmp = tempfile::TempDir::new().unwrap();
        let home = Home::open(Some(tmp.path().to_owned()));
        let spool = Spool::create(&home, [1; 16], "a", 1, "b", 1, 2).unwrap();
        std::fs::remove_dir_all(tmp.path().join("outgoing")).unwrap();
        let (told, route) = (
            Told(AtomicBool::new(false)),
            Route {
                name: "direct",
                text: "",
            },
        );
        done(spool, &told, "b", route);
        assert!(told.0.load(Ordering::Relaxed));
    }
}

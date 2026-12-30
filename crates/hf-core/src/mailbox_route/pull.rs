//! The receiver's side: registers its tokens, then takes what the mailbox holds, one object at a time,
//! and hands each to the receive loop, which decides with the same rules as for any other way.

use std::cmp::Reverse;
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

use hf_proto::common::{Hash32, Id16, PublicKey};
use hf_proto::envelope::chunk::object_max;
use hf_proto::relay::{MailboxItem, TokenUpdate};
use hf_transport_relay::{ConnectionState, MailboxClient, RelayClient};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::api::Core;
use crate::error::Error;
use crate::fsx::{private_options, replace};
use crate::pipe;
use crate::replies::{Answer, Replier};
use crate::service::shared::Sharer;
use crate::source::Incoming;
use crate::state::State;

/// The token hashes this device left at its relay, to remove those of ended pairs.
const REGISTERED: &str = "mailbox.json";
/// The times one object is fetched again before the transfer is left for the next look.
const TRIES: u32 = 4;

/// What the receive loop says of one object.
pub(crate) enum Step {
    /// The transfer expects object `n`.
    Next(u64),
    /// Its files are on disk and recorded: this `ack` goes, then it is deleted.
    Finished(Box<Answer>),
    /// It was a `cancel` from this device of this transfer: it is deleted.
    Cancel(Id16, PublicKey),
    /// Refused or of no use: it is deleted.
    Delete,
    /// It waits for the user, or for room.
    Keep,
}

/// One object out of the mailbox.
pub(crate) struct Fetched {
    pub(crate) object: Incoming,
    /// The device a `cancel` in the mailbox says withdrew this transfer.
    pub(crate) withdrawn_by: Option<PublicKey>,
    pub(crate) reply: oneshot::Sender<Step>,
}

/// The task that pulls, for as long as its round of the receive loop.
pub(crate) struct Puller {
    pub(crate) fetched: mpsc::Receiver<Fetched>,
    task: Option<JoinHandle<()>>,
    /// Kept so that `fetched` never ends.
    _open: mpsc::Sender<Fetched>,
    /// The shared tokens of the same connection, registered for as long.
    _sharer: Sharer,
}

impl Drop for Puller {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

struct Mailbox {
    core: Core,
    client: MailboxClient,
    replier: Replier,
    out: mpsc::Sender<Fetched>,
    cancelled: Vec<(Id16, PublicKey)>,
}

impl Core {
    /// Pulls from this device's mailbox each time `relay` connects and each time it is nudged.
    pub(crate) fn puller(
        &self,
        state: &State,
        relay: Option<Arc<RelayClient>>,
        replier: Replier,
    ) -> Puller {
        let (out, fetched) = mpsc::channel(1);
        let sharer = self.share_at(relay.clone());
        let task = relay.map(|relay| {
            let (core, state, out) = (self.clone(), state.clone(), out.clone());
            tokio::spawn(async move { core.pull_each_time(&state, &relay, replier, out).await })
        });
        Puller {
            fetched,
            task,
            _open: out,
            _sharer: sharer,
        }
    }

    async fn pull_each_time(
        self,
        state: &State,
        relay: &RelayClient,
        replier: Replier,
        out: mpsc::Sender<Fetched>,
    ) {
        let Ok((config, keys)) = pipe::relay_parts(state) else {
            return;
        };
        let origin = config.url.clone();
        let Ok(client) = MailboxClient::new(config, keys) else {
            return;
        };
        let mut mailbox = Mailbox {
            core: self.clone(),
            client,
            replier,
            out,
            cancelled: Vec::new(),
        };
        let mut connection = relay.connection();
        loop {
            let up = *connection.borrow_and_update() == ConnectionState::Up;
            if up && self.mailbox_offer(state, &origin).await.is_some() {
                // A failure is tried again at the next connection or push.
                let _ = mailbox.register(state).await;
                let _ = mailbox.pull().await;
            }
            tokio::select! {
                changed = connection.changed() => if changed.is_err() { return },
                () = self.inner.queue.mail.nudge.notified() => {}
            }
        }
    }
}

impl Mailbox {
    /// Leaves at the relay the hashes this device takes objects with while it is away.
    async fn register(&self, state: &State) -> Result<(), Error> {
        let home = self.core.inner.options.home.as_path();
        let (_, add) = pipe::token_hashes(state);
        let now: HashSet<Hash32> = add.iter().copied().collect();
        let remove = registered(home)
            .into_iter()
            .filter(|h| !now.contains(h))
            .collect();
        let update = TokenUpdate {
            add: add.clone(),
            remove,
            ..TokenUpdate::default()
        };
        self.client.tokens(&update).await?;
        keep(home, &add)
    }

    async fn pull(&mut self) -> Result<(), Error> {
        let mut items = self.client.list().await?;
        // A `cancel` is one object and newer than what it withdraws.
        items.sort_by_key(|i| (i.objects, Reverse(i.deleted_at)));
        for item in items {
            self.take(&item).await;
        }
        Ok(())
    }

    /// One transfer, from its head for as far as the receive loop asks.
    async fn take(&mut self, item: &MailboxItem) {
        let tid = item.transfer;
        let (mut n, mut tries) = (0, 0);
        loop {
            let Ok(bytes) = self.client.get(&tid, n).await else {
                return;
            };
            if bytes.len() as u64 > object_max(n) {
                return;
            }
            self.core.inner.moved.received(bytes.len() as u64, true);
            let Some(step) = self.hand(tid, n, bytes).await else {
                return;
            };
            match step {
                Step::Next(next) => {
                    tries = if next == n { tries + 1 } else { 0 };
                    if tries >= TRIES {
                        return;
                    }
                    n = next;
                }
                // On disk and recorded already: then the `ack`, then the mailbox forgets it.
                Step::Finished(ack) => {
                    self.replier.deliver(*ack).await;
                    break;
                }
                Step::Cancel(of, from) => {
                    self.cancelled.push((of, from));
                    break;
                }
                Step::Delete => break,
                Step::Keep => return,
            }
        }
        // Kept by the relay, the next look finds it finished or refused again.
        let _ = self.client.delete(&tid).await;
    }

    async fn hand(&self, transfer: Id16, n: u64, bytes: Vec<u8>) -> Option<Step> {
        let withdrawn = self.cancelled.iter().find(|(of, _)| *of == transfer);
        let (reply, said) = oneshot::channel();
        let object = Incoming {
            transfer,
            n,
            bytes,
            pipe: true,
            pool: None,
            seen: None,
        };
        let fetched = Fetched {
            object,
            withdrawn_by: withdrawn.map(|(_, from)| *from),
            reply,
        };
        self.out.send(fetched).await.ok()?;
        said.await.ok()
    }
}

fn registered(home: &Path) -> Vec<Hash32> {
    let text = fs::read(home.join(REGISTERED)).ok();
    text.and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default()
}

fn keep(home: &Path, hashes: &[Hash32]) -> Result<(), Error> {
    let path = home.join(REGISTERED);
    let tmp = path.with_extension("tmp");
    let mut file = private_options()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&tmp)?;
    file.write_all(&serde_json::to_vec(hashes)?)?;
    file.sync_all()?;
    Ok(replace(&tmp, &path)?)
}

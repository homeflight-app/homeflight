//! Who does not know yet that a send is withdrawn: each is told again until the `cancel` goes, or until the
//! envelope expires. Kept in the home: the user cancels without a network, or quits at once.

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Mutex, PoisonError};

use hf_proto::common::{Id16, PublicKey};
use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use super::told_of_end;
use crate::api::{Core, device_of};
use crate::control::Reply;
use crate::guardian::LONGEST;
use crate::history::Record;
use crate::replies::{Answer, write};
use crate::state::{self, Store};

/// Those not told yet, in the home.
const LIST: &str = "withdrawn.json";

/// The most kept; over it the oldest goes.
const MOST: usize = 256;

/// Ends, without a value, when a try to tell somebody is over.
pub(crate) type Told = oneshot::Receiver<()>;

/// One that does not know that a send is withdrawn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Untold {
    transfer: Id16,
    /// The identity of the device, hex.
    to: String,
    /// It is left in the server mailbox of `to`, where the send is.
    mailbox: bool,
    /// When nobody needs it any more, unix seconds.
    until: u64,
}

impl Untold {
    /// What its claim and its waits go by.
    fn name(&self) -> String {
        let way = if self.mailbox { "mailbox" } else { "device" };
        format!("cancel {} {way} {}", hex::encode(self.transfer), self.to)
    }
}

/// Those not told yet; `None` until the list is read.
#[derive(Default)]
pub(in crate::service::queue) struct Withdrawn(Mutex<Option<Vec<Untold>>>);

impl Withdrawn {
    /// The list of `home` after `change`, written when it is another one. One that does not read is none, and
    /// what cannot be written is told until the app ends.
    fn change(&self, home: &Path, change: impl FnOnce(&mut Vec<Untold>)) -> Vec<Untold> {
        let path = home.join(LIST);
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let list = kept.get_or_insert_with(|| {
            let read = std::fs::read(&path).ok();
            read.and_then(|list| serde_json::from_slice(&list).ok())
                .unwrap_or_default()
        });
        let before = list.clone();
        change(list);
        if *list != before
            && let Ok(text) = serde_json::to_vec(list)
        {
            let _ = write(&path, &text);
        }
        list.clone()
    }
}

impl Core {
    /// Tells the device of the send `id` of `record` that it is withdrawn, every guardian, own or listed by that
    /// device, as a hand-over that was cut may have left one with all of it, and the server mailbox it is in. Who
    /// cannot be told now is told later. The tries that tell them.
    pub(crate) fn withdraw(&self, id: Id16, record: &Record) -> Vec<Told> {
        let (state, now) = (self.inner.store.load().unwrap_or_default(), state::now());
        // It may have been handed over since `record` was read; without a history only that is left.
        let listed = self.history().sent(&record.id);
        let outbox = listed.as_ref().unwrap_or(record).outbox.as_ref();
        let held = outbox.and_then(|o| o.held_by.clone());
        let until = outbox.map_or(now + LONGEST, |o| o.expires);
        let mailed = outbox.map_or(0, |o| o.mailed_until);
        let to = told_of_end(&state, &record.peer, held);
        let mut new: Vec<Untold> = to
            .into_iter()
            .map(|to| Untold {
                transfer: id,
                to,
                mailbox: false,
                until,
            })
            .collect();
        if mailed > now {
            new.push(Untold {
                transfer: id,
                to: device_of(&record.peer).to_owned(),
                mailbox: true,
                until: mailed,
            });
        }
        let home = &self.inner.options.home;
        self.inner.queue.withdrawn.change(home, |list| {
            list.retain(|old| !new.contains(old));
            list.extend(new.iter().cloned());
            let over = list.len().saturating_sub(MOST);
            list.drain(..over);
        });
        let tries = new
            .into_iter()
            .filter_map(|what| self.tell_withdrawal(what));
        tries.collect()
    }

    /// Tells those that do not know yet, each less and less often: those of `peers`, or all.
    pub(in crate::service::queue) fn tell_withdrawn(&self, peers: Option<&HashSet<String>>) {
        let (home, now) = (&self.inner.options.home, state::now());
        let left = self
            .inner
            .queue
            .withdrawn
            .change(home, |list| list.retain(|what| now < what.until));
        for what in left {
            let heard = peers.is_some_and(|peers| !what.mailbox && peers.contains(&what.to));
            if (heard || peers.is_none()) && self.inner.waits.take(&what.name(), heard, now) {
                drop(self.tell_withdrawal(what));
            }
        }
    }

    /// One try, aside; `None` when one runs.
    fn tell_withdrawal(&self, what: Untold) -> Option<Told> {
        let (core, name) = (self.clone(), what.name());
        let claim = self.claim(&name)?;
        let (over, told) = oneshot::channel();
        let mailbox = what.mailbox;
        let tell = async move {
            let round = core.inner.links.borrow().clone();
            if core.withdrawal_went(&what).await {
                let home = &core.inner.options.home;
                let list = &core.inner.queue.withdrawn;
                list.change(home, |list| list.retain(|other| *other != what));
                core.inner.waits.forget(&name);
            } else if core.other_round(round.as_ref()) {
                core.inner.waits.forget(&name);
            }
            drop((claim, over));
        };
        // The mailbox needs none of the service's connections: it may be stopped.
        if mailbox {
            tokio::spawn(tell);
        } else {
            self.spare(tell);
        }
        Some(told)
    }

    async fn withdrawal_went(&self, what: &Untold) -> bool {
        if what.mailbox {
            let state = self.inner.store.load().unwrap_or_default();
            let put = self.put_cancel(&state, what.transfer, &what.to).await;
            return put.is_ok();
        }
        let to = hex::decode(&what.to).ok();
        let to = to.and_then(|to| PublicKey::try_from(to).ok());
        let (Some(to), Some(replier)) = (to, self.replier()) else {
            return false;
        };
        let (pipe, transfer) = (false, what.transfer);
        let reply = Reply::Cancel { transfer };
        replier.deliver(Answer { to, pipe, reply }).await
    }
}

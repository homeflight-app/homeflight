//! The wakes this home remembers, and which of them the phone answered.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::time::Duration;

use hf_proto::common::PublicKey;
use serde::{Deserialize, Serialize};

use super::{APART, OPEN_APP};
use crate::api::Core;
use crate::error::Error;
use crate::fsx::{private_options, replace};
use crate::history::finished;
use crate::outgoing::HELD_DIR;
use crate::state;

/// The file of the home that keeps the wakes, so that a restart does not ring a phone again.
const WAKES: &str = "wakes.json";
/// The most sends [`WAKES`] remembers.
const REMEMBERED: usize = 256;
/// The notices that wait for a tap on one phone at a time; the server lets 20 wakes an hour through.
const NOTICES: usize = 3;

/// The last wake of one send.
#[derive(Clone, Default, Serialize, Deserialize)]
pub(super) struct Woken {
    pub(super) peer: String,
    pub(super) at: u64,
    /// The wakes that rang for it.
    pub(super) tries: u32,
    /// Whether the last one was sent; `false` when it was refused or nobody answered.
    pub(super) ok: bool,
    /// What its own notice asks for (`wake-notice` key 5); `None` when it shares the wake of another.
    #[serde(default)]
    pub(super) asks: Option<u64>,
    /// The phone gave a sign after it: no other send waits for it.
    #[serde(default)]
    pub(super) spent: bool,
}

#[derive(Default, Serialize, Deserialize)]
pub(in crate::push) struct Log {
    /// By transfer id.
    pub(super) sends: BTreeMap<String, Woken>,
    /// Until when a token the relay could not push with is left alone, by the token's hash.
    pub(in crate::push) held: BTreeMap<String, u64>,
}

impl Woken {
    /// Its notice waits for a tap, and fetches nothing by itself.
    fn tap(&self) -> bool {
        self.asks == Some(OPEN_APP)
    }
}

impl Log {
    /// The wake of `peer` that keeps the send `id` from ringing now: a refused one, its own notice that
    /// waits for a tap, [`NOTICES`] of others, or for a send that needs no `tap`, one nobody answered.
    pub(super) fn instead(&self, peer: &str, id: &str, tap: bool, now: u64) -> Option<&Woken> {
        let recent = |w: &&Woken| w.peer == peer && now < w.at + APART;
        let mine = self.sends.get(id).filter(recent);
        if let Some(mine) = mine.filter(|w| tap && w.tap() && w.ok) {
            return Some(mine);
        }
        let open = || self.sends.values().filter(recent).filter(|w| !w.spent);
        let refused = open().find(|w| !w.ok);
        let alike = open().filter(|w| w.tap() == tap);
        let full = !tap || alike.clone().count() >= NOTICES;
        refused.or_else(|| alike.max_by_key(|w| w.at).filter(|_| full))
    }

    /// Whether a notice of the send `id` itself was asked for: it may have rung.
    pub(in crate::push) fn asked(&self, id: &str) -> bool {
        self.sends.get(id).is_some_and(|w| w.asks.is_some())
    }

    /// Whether a notice of the send `id` itself went out.
    pub(super) fn rang(&self, id: &str) -> bool {
        self.sends.get(id).is_some_and(|w| w.asks.is_some() && w.ok)
    }
}

impl Core {
    /// Something came from `from` at the time `at`: what shared a wake of it and was not taken rings
    /// its own.
    pub(crate) async fn answered(self, from: PublicKey, at: u64) {
        if self.spend(&hex::encode(from), at).await {
            self.inner.queue.heard(&from);
        }
    }

    /// Marks the wakes of `peer` up to `at` as answered; whether there was one. Their count stays: a
    /// phone that comes and never takes a send is not rung for it without end.
    pub(crate) async fn spend(&self, peer: &str, at: u64) -> bool {
        let _turn = self.inner.queue.wakes.lock().await;
        let mut log = self.wake_log();
        let mut any = false;
        for woken in log.sends.values_mut() {
            if woken.peer == peer && woken.at <= at && !woken.spent {
                woken.spent = true;
                any = true;
            }
        }
        // Not saved, the next send only waits longer.
        if any {
            let _ = self.save_wakes(&mut log);
        }
        self.spend_rounds(peer, at) || any
    }

    /// How long until the first wake nobody answered no longer keeps a send from ringing:
    /// a wake of the device `peer`, or of any.
    pub(crate) fn next_ring(&self, peer: Option<&str>) -> Option<Duration> {
        let now = state::now();
        let log = self.wake_log();
        let open = log
            .sends
            .values()
            .filter(|w| !w.spent && peer.is_none_or(|p| w.peer == p));
        let ends = open.filter_map(|w| (w.at + APART).checked_sub(now));
        ends.filter(|left| *left > 0).min().map(Duration::from_secs)
    }

    fn wakes_path(&self) -> PathBuf {
        self.inner.options.home.join(WAKES)
    }

    /// Empty when there is none or it does not read: the worst of it is one wake too many.
    pub(in crate::push) fn wake_log(&self) -> Log {
        let text = fs::read(self.wakes_path()).ok();
        text.and_then(|t| serde_json::from_slice(&t).ok())
            .unwrap_or_default()
    }

    /// Saves `log` without what is over: the holds that ran out, and the sends that have ended and
    /// whose last wake is too old to count for another.
    pub(in crate::push) fn save_wakes(&self, log: &mut Log) -> Result<(), Error> {
        let now = state::now();
        let mut records = self.history().list(now);
        records.retain(|r| !finished(&r.state));
        let held = self.inner.options.home.join(HELD_DIR);
        let waits = |id: &String| records.iter().any(|r| r.id == *id) || held.join(id).is_dir();
        log.sends.retain(|id, w| now < w.at + APART || waits(id));
        while log.sends.len() > REMEMBERED {
            let oldest = log.sends.iter().min_by_key(|(_, w)| w.at);
            let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
                break;
            };
            log.sends.remove(&oldest);
        }
        log.held.retain(|_, until| now < *until);
        let path = self.wakes_path();
        let tmp = path.with_extension("tmp");
        let mut file = private_options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&tmp)?;
        file.write_all(&serde_json::to_vec(log)?)?;
        file.sync_all()?;
        Ok(replace(&tmp, &path)?)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    struct Quiet;

    impl crate::api::EventSink for Quiet {
        fn on_event(&self, _: crate::api::Event) {}
    }

    fn core(home: &std::path::Path) -> Core {
        Core::open(crate::api::Options {
            home: home.to_owned(),
            platform: crate::api::Platform::Linux,
            vault: std::sync::Arc::new(crate::vault::FileVault::new(home.join("master.key"))),
            events: std::sync::Arc::new(Quiet),
            inbox: home.join("inbox"),
            surface: std::sync::Arc::new(crate::api::NoSurface),
        })
        .unwrap()
    }

    #[test]
    fn another_phones_ring_is_not_one_of_this_phone() {
        let tmp = tempfile::TempDir::new().unwrap();
        let core = core(tmp.path());
        let mut log = Log::default();
        let woken = Woken {
            peer: "other".into(),
            at: state::now(),
            ..Woken::default()
        };
        log.sends.insert("a send".into(), woken);
        core.save_wakes(&mut log).unwrap();
        assert!(core.next_ring(None).is_some());
        assert!(core.next_ring(Some("other")).is_some());
        assert!(core.next_ring(Some("this")).is_none());
    }
}

//! An object of the mailbox that never opens.

#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use tokio::sync::{mpsc, oneshot, watch};

use super::{Fetched, Shell, take};
use crate::api::{Core, Event, EventSink, NoSurface, Options, Platform};
use crate::mailbox_route::Step;
use crate::partial::fixture::{Fixture, object};
use crate::replies::Replier;
use crate::report::Report;
use crate::service::links::Links;
use crate::source::Incoming;
use crate::state::Store;
use crate::transfers::Transfers;
use crate::vault::FileVault;

struct Quiet;

impl EventSink for Quiet {
    fn on_event(&self, _: Event) {}
}

impl Report for Quiet {
    fn say(&self, _: &str) {}
    fn result(&self, _: &serde_json::Value, _: &str) {}
}

fn core(home: &Path) -> Core {
    Core::open(Options {
        home: home.to_owned(),
        platform: Platform::Linux,
        vault: Arc::new(FileVault::new(home.join("master.key"))),
        events: Arc::new(Quiet),
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    })
    .unwrap()
}

/// Deleted, or it comes back for ever; and its sender hears a decline, or waits for ever.
#[tokio::test]
async fn a_chunk_that_never_opens_is_declined_and_deleted() {
    let tmp = tempfile::TempDir::new().unwrap();
    let core = core(tmp.path());
    let state = core.inner.store.load().unwrap();
    let (links, _source) = Links::open(&state, true, Arc::default(), Arc::default(), None, None)
        .await
        .unwrap();
    let (messages, _heard) = mpsc::unbounded_channel();
    let replier = Replier::new(state.clone(), links.iroh().unwrap(), None, messages);
    let (_changed, since) = watch::channel(());
    let shell = Shell {
        core: &core,
        report: &Quiet,
        state: &state,
        replier: &replier,
        mail: tokio::sync::Mutex::new(core.puller(&state, None, replier.clone())),
        changed: since,
        ends: 0,
    };
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, _) = f.sealed("a.bin", b"content");
    let mut active = Transfers::default();
    active
        .serve(&object(tid, 0, &head), &ctx, Instant::now())
        .unwrap();
    active.take_answers();
    let mut served = |object: Incoming| {
        let (reply, mut step) = oneshot::channel();
        let fetched = Fetched {
            object,
            withdrawn_by: None,
            reply,
        };
        let (_, sending) = take(&shell, &mut active, &ctx, fetched);
        (step.try_recv().unwrap(), sending.len())
    };
    // Twice more is asked of its sender; the third time is the last.
    for _ in 0..2 {
        let (step, _) = served(object(tid, 1, b"not it"));
        assert!(matches!(step, Step::Next(1)));
    }
    let (step, sent) = served(object(tid, 1, b"not it"));
    assert!(matches!(step, Step::Delete));
    assert_eq!(sent, 1, "one decline");
    // A head that opens for nobody: nobody to tell, and it goes all the same.
    let (step, sent) = served(object([9; 16], 0, b"noise"));
    assert!(matches!(step, Step::Delete));
    assert_eq!(sent, 0);
}

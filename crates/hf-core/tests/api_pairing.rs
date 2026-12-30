//! `Core` pairing: two homes against an in-process relay.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Steps, device, join_by_code};
use hf_core::api::{Core, Event, EventSink, PairFailure, PairStart, PairingStep, RelayConfig};
use hf_core::state::{FileStore, Store};
use hf_core::vault::FileVault;
use tempfile::TempDir;

/// The names in the devices list of a home.
fn devices(home: &Path) -> Vec<String> {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let state = FileStore::new(home.to_owned(), vault).load().unwrap();
    state.devices.into_iter().map(|d| d.name).collect()
}

struct Two {
    tmp: TempDir,
    a: Core,
    a_steps: Steps,
    b: Core,
    b_steps: Steps,
}

async fn two() -> Two {
    let url = common::start_relay().await;
    let tmp = TempDir::new().unwrap();
    let (a, a_steps) = device(&tmp.path().join("a"), "a", &url).await;
    let (b, b_steps) = device(&tmp.path().join("b"), "b", &url).await;
    Two {
        tmp,
        a,
        a_steps,
        b,
        b_steps,
    }
}

impl Two {
    fn lists(&self) -> (Vec<String>, Vec<String>) {
        let home = self.tmp.path();
        (devices(&home.join("a")), devices(&home.join("b")))
    }
}

/// The emojis, the peer's name and its platform of the next step.
async fn emojis(steps: &mut Steps) -> ([String; 4], String, u64) {
    match steps.next().await {
        PairingStep::Emojis {
            emojis,
            peer_name,
            platform,
            person: false,
        } => (emojis, peer_name, platform),
        step => panic!("not the emojis of an own device: {step:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_by_code_gives_the_same_emojis_on_both() {
    let mut t = two().await;
    join_by_code(&t.a, &mut t.a_steps, &t.b).await;
    let (on_a, b_name, platform) = emojis(&mut t.a_steps).await;
    let (on_b, a_name, _) = emojis(&mut t.b_steps).await;
    assert_eq!(on_a, on_b);
    assert_eq!((a_name.as_str(), b_name.as_str(), platform), ("a", "b", 1));
}

/// A double tap or a script: nobody has compared anything yet.
#[tokio::test(flavor = "multi_thread")]
async fn a_yes_before_the_emojis_is_not_kept_for_them() {
    let mut t = two().await;
    let a_id = t.a.pair_start(PairStart::InviteOwnCode).await.unwrap();
    let PairingStep::ShowCode(code) = t.a_steps.next().await else {
        panic!("no code to show");
    };
    t.a.pair_confirm(&a_id, true);
    let b_id = t.b.pair_start(PairStart::JoinCode(code)).await.unwrap();
    emojis(&mut t.a_steps).await;
    emojis(&mut t.b_steps).await;
    t.b.pair_confirm(&b_id, true);
    let early = tokio::time::timeout(Duration::from_secs(1), t.a_steps.next()).await;
    assert!(early.is_err(), "{early:?}");
    assert_eq!(t.lists(), (vec![], vec![]));
    t.a.pair_confirm(&a_id, true);
    let paired = |name: &str| PairingStep::Paired { name: name.into() };
    assert_eq!(t.a_steps.next().await, paired("b"));
    assert_eq!(t.b_steps.next().await, paired("a"));
}

#[tokio::test(flavor = "multi_thread")]
async fn pair_by_link_stores_both_sides() {
    let mut t = two().await;
    let a_id = t.a.pair_start(PairStart::InviteOwnQr).await.unwrap();
    let PairingStep::ShowLink(link) = t.a_steps.next().await else {
        panic!("no link to show");
    };
    let scanned = true;
    let join = PairStart::JoinLink { link, scanned };
    let b_id = t.b.pair_start(join).await.unwrap();
    emojis(&mut t.a_steps).await;
    emojis(&mut t.b_steps).await;
    t.a.pair_confirm(&a_id, true);
    t.b.pair_confirm(&b_id, true);
    let paired = |name: &str| PairingStep::Paired { name: name.into() };
    assert_eq!(t.a_steps.next().await, paired("b"));
    assert_eq!(t.b_steps.next().await, paired("a"));
    assert_eq!(t.lists(), (vec!["b".into()], vec!["a".into()]));
}

/// The side that ends on sending its `pair-done` must not lose it with its socket: the other one would keep
/// nothing. Many in a row, as the loss depends on what is unread at that moment.
#[tokio::test(flavor = "multi_thread")]
async fn twenty_pairings_in_a_row_store_both_sides() {
    for round in 0..20 {
        let mut t = two().await;
        let (a_id, b_id) = join_by_code(&t.a, &mut t.a_steps, &t.b).await;
        emojis(&mut t.a_steps).await;
        emojis(&mut t.b_steps).await;
        t.a.pair_confirm(&a_id, true);
        t.b.pair_confirm(&b_id, true);
        let paired = |name: &str| PairingStep::Paired { name: name.into() };
        assert_eq!(t.a_steps.next().await, paired("b"), "round {round}");
        assert_eq!(t.b_steps.next().await, paired("a"), "round {round}");
        assert_eq!(t.lists(), (vec!["b".into()], vec!["a".into()]));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_pairing_stores_nothing() {
    let mut t = two().await;
    let (a_id, b_id) = join_by_code(&t.a, &mut t.a_steps, &t.b).await;
    emojis(&mut t.a_steps).await;
    emojis(&mut t.b_steps).await;
    t.a.pair_confirm(&a_id, true);
    t.b.pair_confirm(&b_id, false);
    let refused = PairingStep::Failed(PairFailure::Refused);
    assert_eq!(t.a_steps.next().await, refused);
    assert_eq!(t.b_steps.next().await, refused);
    assert_eq!(t.lists(), (vec![], vec![]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_pairing_ends_the_task() {
    let mut t = two().await;
    let (a_id, b_id) = join_by_code(&t.a, &mut t.a_steps, &t.b).await;
    emojis(&mut t.a_steps).await;
    emojis(&mut t.b_steps).await;
    t.a.pair_cancel(&a_id);
    t.b.pair_confirm(&b_id, true);
    let timeout = PairingStep::Failed(PairFailure::Timeout);
    assert_eq!(t.b_steps.next().await, timeout);
    // The task holds a clone of `a`: the home opens again only once it has ended.
    drop(t.a);
    let home = t.tmp.path().join("a");
    for _ in 0..100 {
        if Core::open(common::options(&home).0).is_ok() {
            assert!(devices(&home).is_empty());
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the cancelled task still holds the home");
}

/// Cancels from inside the call that shows the emojis, so while the pairing's task is running.
struct CancelAtEmojis {
    core: Mutex<Option<Core>>,
    told: Arc<dyn EventSink>,
}

impl EventSink for CancelAtEmojis {
    fn on_event(&self, event: Event) {
        if let Event::Pairing { id, step } = &event
            && matches!(step, PairingStep::Emojis { .. })
            && let Some(core) = self.core.lock().unwrap().take()
        {
            core.pair_cancel(id);
        }
        self.told.on_event(event);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancel_while_the_task_runs_is_not_a_no() {
    let url = common::start_relay().await;
    let tmp = TempDir::new().unwrap();
    let (mut options, mut a_steps) = common::options(&tmp.path().join("a"));
    let sink = Arc::new(CancelAtEmojis {
        core: Mutex::new(None),
        told: options.events.clone(),
    });
    options.events = sink.clone();
    let a = Core::open(options).unwrap();
    a.set_name("a").await.unwrap();
    let relay = RelayConfig {
        url: url.clone(),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    a.set_relay(relay).await.unwrap();
    let (b, mut b_steps) = device(&tmp.path().join("b"), "b", &url).await;
    *sink.core.lock().unwrap() = Some(a.clone());
    let (_, b_id) = join_by_code(&a, &mut a_steps, &b).await;
    emojis(&mut b_steps).await;
    b.pair_confirm(&b_id, true);
    let timeout = PairingStep::Failed(PairFailure::Timeout);
    assert_eq!(b_steps.next().await, timeout);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_kind_1_link_not_scanned_is_refused() {
    let mut t = two().await;
    t.a.pair_start(PairStart::InviteOwnQr).await.unwrap();
    let PairingStep::ShowLink(link) = t.a_steps.next().await else {
        panic!("no link to show");
    };
    let scanned = false;
    let join = PairStart::JoinLink { link, scanned };
    t.b.pair_start(join).await.unwrap();
    let refused = PairingStep::Failed(PairFailure::NotFromCamera);
    assert_eq!(t.b_steps.next().await, refused);
    assert_eq!(t.lists(), (vec![], vec![]));
}

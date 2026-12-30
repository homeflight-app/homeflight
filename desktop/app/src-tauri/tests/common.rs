//! An in-process relay and two paired [`AppState`]s, after `crates/hf-core/tests/common`.
#![allow(
    dead_code,
    missing_docs,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic
)]

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hf_core::api::{Event, EventSink, NoSurface, Options, PairingStep, Platform, SurfaceState};
use hf_core::vault::FileVault;
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use homeflight_lib::commands::device::RelayArg;
use homeflight_lib::commands::pairing::PairStart;
use homeflight_lib::state::AppState;
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

async fn start_relay() -> String {
    relay_on(TcpListener::bind("127.0.0.1:0").await.unwrap())
}

/// A relay behind `listener`, and its URL.
///
/// # Panics
/// When it does not start.
pub fn relay_on(listener: TcpListener) -> String {
    let url = format!("http://{}", listener.local_addr().unwrap());
    relay_behind(listener, url)
}

/// A relay on `listener` that everybody calls by `url`.
///
/// # Panics
/// When it does not start.
pub fn relay_behind(listener: TcpListener, url: String) -> String {
    let mut config = Config {
        origin: url.clone(),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.pair_per_ip_hour = 10_000;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let state = State::new(config, Clock::manual(now.as_secs()).0).unwrap();
    tokio::spawn(async move {
        let _ = hf_relay::serve(listener, state).await;
    });
    url
}

struct Sink(UnboundedSender<Event>);

impl EventSink for Sink {
    fn on_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

/// The next step of a pairing.
///
/// # Panics
/// When none comes in 20 s.
pub async fn step(events: &mut UnboundedReceiver<Event>) -> PairingStep {
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv()).await;
        if let Event::Pairing { step, .. } = event.expect("an event within 20 s").unwrap() {
            return step;
        }
    }
}

/// An app with no relay, whose things are in `name`.
#[must_use]
pub fn device_at(homes: &TempDir, name: &str) -> AppState {
    opened(homes, name).0
}

/// The app whose things are in `name`, as a new start of it.
#[must_use]
pub fn opened(homes: &TempDir, name: &str) -> (AppState, UnboundedReceiver<Event>) {
    opened_on(homes, name, Arc::new(NoSurface))
}

fn opened_on(
    homes: &TempDir,
    name: &str,
    surface: Arc<dyn SurfaceState>,
) -> (AppState, UnboundedReceiver<Event>) {
    let home = homes.path().join(name);
    let (sender, events) = mpsc::unbounded_channel();
    let app = AppState::open(Options {
        vault: Arc::new(FileVault::new(home.join("master.key"))),
        events: Arc::new(Sink(sender)),
        inbox: homes.path().join(format!("{name}-inbox")),
        surface,
        platform: Platform::Linux,
        home,
    });
    (app, events)
}

async fn device(
    homes: &TempDir,
    name: &str,
    url: &str,
    surface: Arc<dyn SurfaceState>,
) -> (AppState, UnboundedReceiver<Event>) {
    let (app, events) = opened_on(homes, name, surface);
    app.set_name(name).await.unwrap();
    // An iroh relay nobody answers at: every object goes by the pipe.
    let relay = serde_json::json!({
        "url": url, "dev": true, "pinCert": null,
        "irohRelay": "http://127.0.0.1:9", "irohPinCert": null,
    });
    let relay: RelayArg = serde_json::from_value(relay).unwrap();
    app.set_relay(relay).await.unwrap();
    (app, events)
}

/// Two started apps, what each one's engine says from then on, and the directory of their homes.
pub struct Pair {
    pub a: AppState,
    pub b: AppState,
    pub a_events: UnboundedReceiver<Event>,
    pub b_events: UnboundedReceiver<Event>,
    pub homes: TempDir,
}

/// The code the pairing that just began shows.
///
/// # Panics
/// When it shows none.
pub async fn join_code(events: &mut UnboundedReceiver<Event>) -> String {
    match step(events).await {
        PairingStep::ShowCode(code) => code,
        step => panic!("no code to show: {step:?}"),
    }
}

/// `a` shows the code of `invite` and `b` joins with it; both say yes.
async fn join(
    (a, a_events): (&AppState, &mut UnboundedReceiver<Event>),
    (b, b_events): (&AppState, &mut UnboundedReceiver<Event>),
    invite: PairStart,
) {
    let person = matches!(invite, PairStart::InvitePerson { .. });
    let a_id = a.pair_start(invite).await.unwrap();
    let code = join_code(a_events).await;
    let join = if person {
        PairStart::JoinPersonCode { code }
    } else {
        PairStart::JoinCode { code }
    };
    let b_id = b.pair_start(join).await.unwrap();
    for (app, id, events) in [(a, a_id, &mut *a_events), (b, b_id, &mut *b_events)] {
        let step = step(events).await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        app.pair_confirm(&id, true).unwrap();
    }
    for events in [a_events, b_events] {
        let step = step(events).await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
}

/// `a` and `b`, not started, that do not know each other.
///
/// # Panics
/// When their relay does not start.
pub async fn strangers() -> Pair {
    strangers_on(Arc::new(NoSurface)).await
}

async fn strangers_on(surface: Arc<dyn SurfaceState>) -> Pair {
    let url = start_relay().await;
    let homes = TempDir::new().unwrap();
    let (a, a_events) = device(&homes, "a", &url, Arc::clone(&surface)).await;
    let (b, b_events) = device(&homes, "b", &url, surface).await;
    Pair {
        a,
        b,
        a_events,
        b_events,
        homes,
    }
}

/// `a` and `b` paired with a code of `invite`, which `a` shows.
///
/// # Panics
/// When a step of the pairing does not happen.
pub async fn paired_by(invite: PairStart) -> Pair {
    paired_on(invite, Arc::new(NoSurface)).await
}

/// [`paired_by`], on computers in the state `surface` says.
///
/// # Panics
/// As there.
pub async fn paired_on(invite: PairStart, surface: Arc<dyn SurfaceState>) -> Pair {
    let mut pair = strangers_on(surface).await;
    let a = (&pair.a, &mut pair.a_events);
    join(a, (&pair.b, &mut pair.b_events), invite).await;
    pair.a.core().unwrap().start().await;
    pair.b.core().unwrap().start().await;
    pair
}

/// Two started apps, `a` and `b`, paired by code, and the directory of their homes.
pub async fn paired_apps() -> (AppState, AppState, TempDir) {
    let Pair { a, b, homes, .. } = paired_by(PairStart::InviteOwnCode).await;
    (a, b, homes)
}

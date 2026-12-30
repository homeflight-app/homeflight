//! An in-process relay (dev), as the `hf-cli` tests start it.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

pub mod bind;
pub mod fake;
pub mod people;
pub mod push;
pub mod relay;
pub mod trio;

#[allow(unused_imports)] // not every test plays one
pub use fake::fake_receiver;
#[allow(unused_imports)]
pub use relay::{Restartable, start_relay};

use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

use hf_core::api::{
    Core, Direction, Event, EventSink, FileSource, NoSurface, Options, PairStart, PairingStep,
    Platform, RelayConfig, Transfer,
};
use hf_core::vault::FileVault;
use hf_delivery::{SendState, WaitReason};
use tempfile::TempDir;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

struct Sink(UnboundedSender<Event>);

impl EventSink for Sink {
    fn on_event(&self, event: Event) {
        let _ = self.0.send(event);
    }
}

/// The events a `Core` told of: its pairing steps and its transfers.
pub struct Steps(UnboundedReceiver<Event>);

impl Steps {
    pub async fn event(&mut self) -> Event {
        let event = tokio::time::timeout(Duration::from_mins(1), self.0.recv()).await;
        event.expect("an event within 60 s").unwrap()
    }

    /// The next step, of whichever pairing.
    pub async fn next(&mut self) -> PairingStep {
        loop {
            if let Event::Pairing { step, .. } = self.event().await {
                return step;
            }
        }
    }

    /// The next thing received.
    pub async fn transfer(&mut self) -> Transfer {
        loop {
            let transfer = self.any_transfer().await;
            if transfer.direction == Direction::Received {
                return transfer;
            }
        }
    }

    /// The next transfer, sent or received.
    pub async fn any_transfer(&mut self) -> Transfer {
        loop {
            if let Event::Transfer(transfer) = self.event().await {
                return transfer;
            }
        }
    }

    /// Every event waiting to be read.
    pub fn waiting(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.0.try_recv().ok()).collect()
    }

    /// Whether no transfer is waiting to be read.
    pub fn no_transfer(&mut self) -> bool {
        std::iter::from_fn(|| self.0.try_recv().ok()).all(|e| !matches!(e, Event::Transfer(_)))
    }
}

/// The options of a home whose pairing steps go to the returned [`Steps`].
pub fn options(home: &Path) -> (Options, Steps) {
    let (sender, steps) = mpsc::unbounded_channel();
    let options = Options {
        home: home.to_owned(),
        platform: Platform::Linux,
        vault: Arc::new(FileVault::new(home.join("master.key"))),
        events: Arc::new(Sink(sender)),
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    };
    (options, Steps(steps))
}

/// A `Core` with this name and relay.
pub async fn device(home: &Path, name: &str, url: &str) -> (Core, Steps) {
    let (options, steps) = options(home);
    let core = Core::open(options).unwrap();
    core.set_name(name).await.unwrap();
    let relay = RelayConfig {
        url: url.to_owned(),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    core.set_relay(relay).await.unwrap();
    (core, steps)
}

/// Gives `core` an iroh relay nobody answers at: iroh finds no way. Tests that need only the pipe also
/// run with `HF_TEST_NO_LAN` set so mDNS does not find the other home.
pub async fn pipe_only(core: &Core, url: &str) {
    let config = RelayConfig {
        url: url.to_owned(),
        dev: true,
        pin_cert: None,
        // A build without iroh has no way but the pipe.
        iroh_relay: cfg!(feature = "iroh").then(|| "http://127.0.0.1:9".into()),
        iroh_pin_cert: None,
    };
    core.set_relay(config).await.unwrap();
}

/// `a` shows a code and `b` types it: the two pairing ids, up to before either user answers.
pub async fn join_by_code(a: &Core, a_steps: &mut Steps, b: &Core) -> (String, String) {
    let a_id = a.pair_start(PairStart::InviteOwnCode).await.unwrap();
    let PairingStep::ShowCode(code) = a_steps.next().await else {
        panic!("no code to show");
    };
    let b_id = b.pair_start(PairStart::JoinCode(code)).await.unwrap();
    (a_id, b_id)
}

/// The relay of [`paired_cores`], which also keeps the two homes and what each tells.
pub struct Relay {
    pub server: Restartable,
    pub homes: TempDir,
    pub a_events: Steps,
    pub b_events: Steps,
}

/// Two homes, `a` and `b`, paired by code through an in-process relay.
pub async fn paired_cores() -> (Core, Core, Relay) {
    paired_cores_on(Restartable::start()).await
}

/// [`paired_cores`] through `server`.
pub async fn paired_cores_on(server: Restartable) -> (Core, Core, Relay) {
    let url = &server.url;
    let homes = TempDir::new().unwrap();
    let (a, mut a_steps) = device(&homes.path().join("a"), "a", url).await;
    let (b, mut b_steps) = device(&homes.path().join("b"), "b", url).await;
    let (a_id, b_id) = join_by_code(&a, &mut a_steps, &b).await;
    for (core, id, steps) in [(&a, a_id, &mut a_steps), (&b, b_id, &mut b_steps)] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(&id, true);
    }
    for steps in [&mut a_steps, &mut b_steps] {
        assert!(matches!(steps.next().await, PairingStep::Paired { .. }));
    }
    let relay = Relay {
        server,
        homes,
        a_events: a_steps,
        b_events: b_steps,
    };
    (a, b, relay)
}

pub const WAITING: SendState = SendState::Waiting(WaitReason::DeviceOn);

/// Set in the child run of a test: the queue's timer and the clock are set for a whole process.
pub const CHILD: &str = "HF_TEST_QUEUE_CHILD";

/// Runs the test `name` alone in a new process with `envs`, and fails if it fails.
pub fn run_child(name: &str, envs: &[(&str, &str)]) {
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .envs(envs.iter().copied())
        .status()
        .unwrap();
    assert!(status.success());
}

pub async fn send(relay: &Relay, from: &Core, name: &str) -> (String, PathBuf) {
    let path = relay.homes.path().join(name);
    fs::write(&path, name).unwrap();
    let files = vec![FileSource::Path(path.clone())];
    (from.send_files("b", files).await.unwrap(), path)
}

pub fn state_of(core: &Core, id: &str) -> SendState {
    let sent = core.transfers().into_iter();
    let mut sent = sent.filter(|t| t.direction == Direction::Sent && t.id == id);
    sent.next().unwrap().state
}

pub async fn until(core: &Core, id: &str, wanted: impl Fn(&SendState) -> bool) {
    let reached = async {
        while !wanted(&state_of(core, id)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let done = tokio::time::timeout(Duration::from_mins(1), reached).await;
    assert!(done.is_ok(), "stays {:?}", state_of(core, id));
}

pub fn delivered(state: &SendState) -> bool {
    matches!(state, SendState::Delivered(_))
}

pub fn spools(home: &Path) -> usize {
    fs::read_dir(home.join("outgoing")).unwrap().count()
}

/// The end of a send is told first; its spool goes just after.
pub async fn no_spools(home: &Path) {
    let gone = async {
        while spools(home) > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let gone = tokio::time::timeout(Duration::from_secs(20), gone).await;
    gone.expect("the spool stays");
}

/// Whether IPv4 multicast works here: join 224.0.0.251, send to it with loopback on and hear it.
async fn multicast_works() -> bool {
    let Ok(socket) = tokio::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).await else {
        return false;
    };
    let Ok(local) = socket.local_addr() else {
        return false;
    };
    let group = Ipv4Addr::new(224, 0, 0, 251);
    if socket.set_multicast_loop_v4(true).is_err()
        || socket
            .join_multicast_v4(group, Ipv4Addr::UNSPECIFIED)
            .is_err()
    {
        return false;
    }
    let dest = SocketAddr::from((group, local.port()));
    if socket.send_to(b"homeflight-probe", dest).await.is_err() {
        return false;
    }
    let mut buf = [0u8; 32];
    match tokio::time::timeout(Duration::from_secs(2), socket.recv_from(&mut buf)).await {
        Ok(Ok((n, _))) => &buf[..n] == b"homeflight-probe",
        _ => false,
    }
}

/// Skips `name` when the machine has no multicast; otherwise the test must assert.
pub async fn needs_multicast(name: &str) -> bool {
    if multicast_works().await {
        return true;
    }
    eprintln!("SKIPPED {name}: no multicast on this machine");
    false
}

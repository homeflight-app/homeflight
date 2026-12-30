//! Engines on an in-process relay, for the tests that need two of them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#![allow(dead_code)] // each test binary uses its own part

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hf_ffi::{
    Direction, EventCallback, FfiError, FfiEvent, HfCore, PairingStep, RelayConfig,
    SurfaceCallback, Transfer, VaultCallback,
};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};

pub struct Vault;

impl VaultCallback for Vault {
    fn master_key(&self) -> Result<Vec<u8>, FfiError> {
        Ok(vec![7; 32])
    }
}

pub struct Surface;

impl SurfaceCallback for Surface {
    fn locked(&self) -> Result<bool, FfiError> {
        Ok(true)
    }

    fn focused(&self) -> Result<bool, FfiError> {
        Ok(false)
    }
}

pub struct Events(pub UnboundedSender<FfiEvent>);

impl EventCallback for Events {
    fn on_event(&self, event: FfiEvent) -> Result<(), FfiError> {
        let _ = self.0.send(event);
        Ok(())
    }
}

/// One engine, its home and what it told.
pub struct Phone {
    pub core: Arc<HfCore>,
    pub home: PathBuf,
    pub events: UnboundedReceiver<FfiEvent>,
}

pub fn open(home: &std::path::Path) -> (Arc<HfCore>, UnboundedReceiver<FfiEvent>) {
    let (sender, events) = mpsc::unbounded_channel();
    let core = HfCore::open(
        home.join("state").to_string_lossy().into_owned(),
        home.join("inbox").to_string_lossy().into_owned(),
        6,
        Box::new(Vault),
        Box::new(Events(sender)),
        Box::new(Surface),
    )
    .unwrap();
    (core, events)
}

pub async fn start_relay() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mut config = Config {
        origin: url.clone(),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    config.limits.pair_per_ip_hour = 10_000;
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let state = State::new(config, Clock::manual(now).0).unwrap();
    tokio::spawn(async move {
        let _ = hf_relay::serve(listener, state).await;
    });
    url
}

pub async fn phone(home: PathBuf, name: &str, url: &str) -> Phone {
    let (core, events) = open(&home);
    core.set_name(name.into()).await.unwrap();
    let relay = RelayConfig {
        url: url.into(),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    core.set_relay(relay).await.unwrap();
    Phone { core, home, events }
}

impl Phone {
    /// The first event `wanted` answers for.
    pub async fn hear<T>(&mut self, wanted: impl Fn(FfiEvent) -> Option<T>) -> T {
        let heard = async {
            loop {
                if let Some(found) = wanted(self.events.recv().await.unwrap()) {
                    return found;
                }
            }
        };
        let heard = tokio::time::timeout(Duration::from_mins(1), heard).await;
        heard.expect("the event within a minute")
    }

    pub async fn step(&mut self) -> PairingStep {
        self.hear(|event| match event {
            FfiEvent::Pairing { step, .. } => Some(step),
            _ => None,
        })
        .await
    }

    pub async fn transfer(&mut self, wanted: impl Fn(&Transfer) -> bool) -> Transfer {
        self.hear(|event| match event {
            FfiEvent::Transfer { transfer } if wanted(&transfer) => Some(transfer),
            _ => None,
        })
        .await
    }

    pub async fn received(&mut self) -> Transfer {
        self.transfer(|t| matches!(t.direction, Direction::Received))
            .await
    }
}

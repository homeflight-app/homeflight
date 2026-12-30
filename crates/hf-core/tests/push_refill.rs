//! Wake tokens that travel after pairing and with every exchange (wire §7.2 type 8, §11.2 rule 5).
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;
#[path = "push_refill/persons.rs"]
mod persons;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{Steps, join_by_code, options};
use hf_core::api::{Core, FileSource, PairingStep, Platform, PushService, RelayConfig};
use hf_core::control::{self, Reply};
use hf_core::state::{Device, FileStore, PairKind, State, Store, StoredWakeToken, now};
use hf_core::vault::FileVault;
use hf_crypto::keys::{PushSigningKey, Signer};
use hf_crypto::push::{PushSecret, open_wake_token};
use hf_proto::common::Id16;
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::push::{PushKey, PushKeys, PushRequest, WakeScope, WakeToken};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State as RelayState};
use tempfile::TempDir;
use tokio::net::TcpListener;

const DAY: u64 = 24 * 3600;
const HOUR: u64 = 3600;
const TOKEN: &str = "fcm-registration-token-of-this-phone";

/// A dev relay whose key list holds `secret`'s key, signed by `signer`.
async fn relay(secret: &PushSecret, signer: &PushSigningKey) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let list = PushKeys {
        keys: vec![PushKey {
            key_id: secret.key_id(),
            recipient: secret.recipient(),
            not_after: now() + 30 * DAY,
            ..PushKey::default()
        }],
        issued: now(),
        ..PushKeys::default()
    };
    let mut config = Config {
        origin: url.clone(),
        push_keys_hex: Some(hex::encode(signer.sign(list).encode())),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    config.limits.ip_per_second = 10_000;
    let state = RelayState::new(config, Clock::manual(now()).0).unwrap();
    tokio::spawn(async move { hf_relay::serve(listener, state).await });
    url
}

fn dev_signer() -> PushSigningKey {
    PushSigningKey::from_seed(&hf_relay::keys::DEV_SIGNER_SEED)
}

fn store(home: &Path) -> FileStore {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault)
}

fn state(home: &Path) -> State {
    store(home).load().unwrap()
}

fn card(home: &Path) -> Card {
    let card = hex::decode(state(home).card.unwrap()).unwrap();
    SignedCard::decode(&card).unwrap().unverified().clone()
}

/// The one device `home` is paired with.
fn peer(home: &Path) -> Device {
    state(home).devices.remove(0)
}

/// Changes the device a running core is paired with, which no real process does.
async fn change_peer(core: &Core, change: impl FnOnce(&mut Device) + Send) {
    let edit = core.edit_state(|state| change(&mut state.devices[0]));
    edit.await.unwrap();
}

async fn open(home: &Path, platform: Platform, url: &str) -> (Core, Steps) {
    let (mut options, steps) = options(home);
    options.platform = platform;
    let core = Core::open(options).unwrap();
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

async fn set_token(phone: &Core, token: &str) {
    phone
        .set_push_token(PushService::Fcm, token, "project", false)
        .await
        .unwrap();
}

/// Waits, at most 20 s, until `done` is true.
async fn until(what: &str, done: impl Fn() -> bool) {
    let wait = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(20), wait).await;
    assert!(waited.is_ok(), "{what}");
}

/// An Android phone with a push token and a PC, both receiving, paired by code.
struct Pair {
    phone: Core,
    pc: Core,
    pc_steps: Steps,
    homes: TempDir,
}

impl Pair {
    async fn on(url: &str) -> Pair {
        let homes = TempDir::new().unwrap();
        let (pc, mut pc_steps) = open(&homes.path().join("pc"), Platform::Linux, url).await;
        let (phone, mut steps) = open(&homes.path().join("phone"), Platform::Android, url).await;
        set_token(&phone, TOKEN).await;
        pc.start().await;
        phone.start().await;
        let pairing = async {
            let (a, b) = join_by_code(&pc, &mut pc_steps, &phone).await;
            loop {
                if let PairingStep::Emojis { .. } = pc_steps.next().await {
                    break;
                }
            }
            while !matches!(steps.next().await, PairingStep::Emojis { .. }) {}
            pc.pair_confirm(&a, true);
            phone.pair_confirm(&b, true);
            while !matches!(pc_steps.next().await, PairingStep::Paired { .. }) {}
            while !matches!(steps.next().await, PairingStep::Paired { .. }) {}
        };
        let paired = tokio::time::timeout(Duration::from_secs(20), pairing).await;
        paired.expect("pairing does not wait on tokens");
        Pair {
            phone,
            pc,
            pc_steps,
            homes,
        }
    }

    fn pc_home(&self) -> PathBuf {
        self.homes.path().join("pc")
    }

    fn phone_home(&self) -> PathBuf {
        self.homes.path().join("phone")
    }

    /// Waits until the PC holds tokens and the phone knows it handed them over.
    async fn refilled(&self) {
        let (pc, phone) = (self.pc_home(), self.phone_home());
        until("no tokens came", || {
            !peer(&pc).wake_tokens.is_empty() && peer(&phone).wake_sent > 0
        })
        .await;
    }

    /// The PC sends a file and the phone's `ack` comes back.
    async fn send_to_phone(&mut self) {
        let file = self.homes.path().join("file.txt");
        std::fs::write(&file, b"hello").unwrap();
        let to = peer(&self.pc_home()).identity;
        let files = vec![FileSource::Path(file)];
        self.pc.send_files(&to, files).await.unwrap();
        loop {
            let transfer = self.pc_steps.any_transfer().await;
            if matches!(transfer.state, hf_delivery::SendState::Delivered(_)) {
                return;
            }
        }
    }
}

fn opened(
    stored: &StoredWakeToken,
    secret: &PushSecret,
    mailbox: Id16,
    scope: &WakeScope,
) -> String {
    let token = WakeToken::decode(&hex::decode(&stored.bytes).unwrap()).unwrap();
    let request = PushRequest {
        token,
        mailbox: Some(mailbox),
        ..PushRequest::default()
    };
    let body = open_wake_token(&request, std::slice::from_ref(secret), now()).unwrap();
    assert_eq!(&body.scope, scope);
    body.push_token
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_with_a_phone_stores_its_wake_tokens() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer()).await;
    let pair = Pair::on(&url).await;
    pair.refilled().await;
    let held = peer(&pair.pc_home());
    let phone = peer(&pair.phone_home());
    assert_eq!(held.wake_tokens.len(), 2);
    assert_eq!(held.relation, phone.relation);
    assert_eq!(held.relation.len(), 32);
    // The token names the relation agreed at pairing and this phone's mailbox.
    let seed = hex::decode(state(&pair.phone_home()).mailbox).unwrap();
    let mailbox = hf_crypto::keys::MailboxKey::from_seed(&seed.try_into().unwrap()).public();
    let mailbox = hf_crypto::ids::mailbox_id(&mailbox);
    let scope = WakeScope::Relation {
        mailbox,
        relation: hex::decode(&held.relation).unwrap().try_into().unwrap(),
    };
    assert_eq!(
        opened(&held.wake_tokens[0], &secret, mailbox, &scope),
        TOKEN
    );
    let shown = format!("{:?}", state(&pair.pc_home()));
    assert!(!shown.contains(&held.wake_tokens[0].bytes));
    // The PC has no push token: the phone holds none of its.
    assert!(phone.wake_tokens.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_peer_that_drops_the_first_tokens_has_them_within_a_minute() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let pair = Pair::on(&url).await;
    pair.refilled().await;
    // As a PC that had not saved the pair yet: the phone counts them as given.
    change_peer(&pair.pc, |d| d.wake_tokens.clear()).await;
    let pc = pair.pc_home();
    let again = async {
        while peer(&pc).wake_tokens.is_empty() {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let again = tokio::time::timeout(Duration::from_mins(1), again).await;
    assert!(again.is_ok(), "no tokens came again");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_relay_whose_keys_do_not_verify_pairs_without_tokens() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &PushSigningKey::generate().unwrap()).await;
    let mut pair = Pair::on(&url).await;
    pair.send_to_phone().await;
    assert!(peer(&pair.pc_home()).wake_tokens.is_empty());
    assert_eq!(peer(&pair.phone_home()).wake_sent, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ack_from_a_phone_brings_fresh_tokens_at_most_once_per_hour() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let mut pair = Pair::on(&url).await;
    pair.refilled().await;
    change_peer(&pair.phone, |d| d.paired -= HOUR).await;
    change_peer(&pair.pc, |d| d.wake_tokens.clear()).await;
    // Handed over a moment ago: the ack brings nothing.
    pair.send_to_phone().await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(peer(&pair.pc_home()).wake_tokens.is_empty());
    // Handed over two hours ago: they still last 22, and the ack brings new ones all the same.
    change_peer(&pair.phone, |d| d.wake_sent -= 2 * HOUR).await;
    pair.send_to_phone().await;
    pair.refilled().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn expired_tokens_are_dropped() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let pair = Pair::on(&url).await;
    pair.refilled().await;
    let seeded = |bytes: &str, expires| StoredWakeToken {
        bytes: bytes.into(),
        expires,
    };
    change_peer(&pair.pc, |d| {
        d.wake_tokens = vec![
            seeded("00", now() - 1),
            seeded("01", now() + HOUR),
            seeded("02", now() + 2 * HOUR),
            seeded("03", now() + 3 * HOUR),
        ];
    })
    .await;
    // Another refill with the push token it has: another one would drop the seeded ones too.
    change_peer(&pair.phone, |d| d.wake_sent = 0).await;
    set_token(&pair.phone, TOKEN).await;
    let pc = pair.pc_home();
    let held = || peer(&pc).wake_tokens;
    until("no refill", || held().iter().any(|t| t.bytes.len() > 2)).await;
    let kept: Vec<String> = held().into_iter().map(|t| t.bytes).collect();
    // The two new ones and the two newest of those that have not expired.
    assert_eq!(kept.len(), 4);
    assert_eq!(&kept[2..], ["03", "02"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pair_without_a_relation_id_gets_one_at_the_next_exchange() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let pair = Pair::on(&url).await;
    pair.refilled().await;
    change_peer(&pair.pc, |d| d.wake_tokens.clear()).await;
    change_peer(&pair.phone, |d| {
        d.relation.clear();
        d.wake_sent = 0;
    })
    .await;
    set_token(&pair.phone, TOKEN).await;
    pair.refilled().await;
    assert_eq!(peer(&pair.phone_home()).relation.len(), 32);
}

#[tokio::test(flavor = "multi_thread")]
async fn wake_tokens_from_a_stranger_are_dropped() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let pair = Pair::on(&url).await;
    pair.refilled().await;
    let phone = state(&pair.phone_home());
    let to = hf_core::peer::find(&phone, &phone.devices[0].identity, now()).unwrap();
    let tokens = Reply::WakeTokens(peer(&pair.pc_home()).wake_tokens);
    let (_, bytes) = control::seal(&phone, &to, &tokens, now()).unwrap();
    assert!(control::open(&state(&pair.pc_home()), &bytes, now()).is_ok());
    let id = peer(&pair.pc_home()).identity;
    pair.pc.remove_destination(&id).await.unwrap();
    assert!(control::open(&state(&pair.pc_home()), &bytes, now()).is_err());
    // A refill from the removed phone leaves nothing: its tokens went with the pair.
    set_token(&pair.phone, "another-token").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(state(&pair.pc_home()).devices.is_empty());
}

#[tokio::test]
async fn the_card_says_the_real_platform() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let home = TempDir::new().unwrap();
    let (core, _) = open(home.path(), Platform::Android, &url).await;
    let first = card(home.path());
    assert_eq!(first.platform, 6);
    drop(core);
    let (mut options, _steps) = options(home.path());
    options.platform = Platform::Ios;
    let _core = Core::open(options).unwrap();
    let after = card(home.path());
    assert_eq!((after.platform, after.seq), (4, first.seq + 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_forecast_counts_the_stored_tokens() {
    let url = relay(&PushSecret::generate(1), &dev_signer()).await;
    let pair = Pair::on(&url).await;
    pair.refilled().await;
    pair.phone.stop().await;
    // The relay takes a moment to see the phone gone.
    tokio::time::sleep(Duration::from_secs(1)).await;
    let to = peer(&pair.pc_home()).identity;
    let with = pair.pc.forecast(&to, 10).await.unwrap();
    change_peer(&pair.pc, |d| {
        d.wake_tokens.clear();
        d.push_registration = None;
    })
    .await;
    let without = pair.pc.forecast(&to, 10).await.unwrap();
    assert_ne!(with.phrases, without.phrases);
}

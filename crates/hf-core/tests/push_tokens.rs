//! A phone's card and its wake tokens (wire §3.3 keys 6 and 7, §11.1, §11.2).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use hf_core::Error;
use hf_core::api::{
    Core, Event, EventSink, NoSurface, Options, Platform, PushService, RelayConfig,
};
use hf_core::push::tokens::{mint_for, mint_self};
use hf_core::state::{Device, FileStore, PairKind, State, Store};
use hf_core::vault::FileVault;
use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, PushSigningKey, Signer};
use hf_crypto::push::{PushSecret, open_wake_token};
use hf_proto::common::Id16;
use hf_proto::identity::card::{Card, SignedCard};
use hf_proto::push::{PushKey, PushKeys, PushRequest, WakeBody, WakeScope, WakeToken};
use hf_relay::config::Config;
use hf_relay::state::{Clock, State as RelayState};
use tempfile::TempDir;
use tokio::net::TcpListener;

const DAY: u64 = 24 * 3600;
const TOKEN: &str = "fcm-registration-token-of-this-phone";
const PEER: &str = "aa";
const RELATION: Id16 = [7; 16];

struct Silent;

impl EventSink for Silent {
    fn on_event(&self, _: Event) {}
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

/// A dev relay whose key list holds `secret`'s key, signed by `signer`, issued at `issued`.
async fn relay(secret: &PushSecret, signer: &PushSigningKey, issued: u64) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let list = PushKeys {
        keys: vec![PushKey {
            key_id: secret.key_id(),
            recipient: secret.recipient(),
            not_after: now() + 30 * DAY,
            ..PushKey::default()
        }],
        issued,
        ..PushKeys::default()
    };
    let mut config = Config {
        origin: url.clone(),
        push_keys_hex: Some(hex::encode(signer.sign(list).encode())),
        ..Config::default()
    };
    config.pow.bits = 4;
    config.pow.memory_kib = 8;
    let state = RelayState::new(config, Clock::manual(now()).0).unwrap();
    tokio::spawn(async move { hf_relay::serve(listener, state).await });
    url
}

fn dev_signer() -> PushSigningKey {
    PushSigningKey::from_seed(&hf_relay::keys::DEV_SIGNER_SEED)
}

fn open(home: &Path, platform: Platform) -> Core {
    Core::open(Options {
        home: home.to_owned(),
        platform,
        vault: Arc::new(FileVault::new(home.join("master.key"))),
        events: Arc::new(Silent),
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    })
    .unwrap()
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

async fn use_relay(core: &Core, url: &str) {
    core.set_relay(RelayConfig {
        url: url.to_owned(),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    })
    .await
    .unwrap();
}

/// An Android phone with a push token, paired with `PEER`, on the relay at `url`.
async fn phone(home: &Path, url: &str) -> Core {
    let core = open(home, Platform::Android);
    use_relay(&core, url).await;
    core.set_push_token(PushService::Fcm, TOKEN, "project", false)
        .await
        .unwrap();
    let mut state = state(home);
    state.devices.push(Device {
        identity: PEER.to_owned(),
        ..Device::default()
    });
    store(home).save(&state).unwrap();
    core
}

/// What `hf-push` reads in `token` when asked to wake `mailbox` at `at`.
fn opened(token: WakeToken, mailbox: Option<Id16>, secret: PushSecret, at: u64) -> WakeBody {
    let request = PushRequest {
        token,
        mailbox,
        ..PushRequest::default()
    };
    open_wake_token(&request, &[secret], at).unwrap()
}

fn mailbox(home: &Path) -> Id16 {
    let seed = hex::decode(state(home).mailbox).unwrap();
    mailbox_id(&MailboxKey::from_seed(&seed.try_into().unwrap()).public())
}

#[tokio::test]
async fn a_phone_card_says_how_to_wake_it() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer(), now()).await;
    for (platform, service, wake, background) in [
        (Platform::Android, PushService::Fcm, 2, true),
        (Platform::Ios, PushService::Apns, 1, false),
    ] {
        let home = TempDir::new().unwrap();
        let core = open(home.path(), platform);
        use_relay(&core, &url).await;
        let before = card(home.path());
        assert_eq!(before.wake, 0);
        core.set_push_token(service, TOKEN, "topic", false)
            .await
            .unwrap();
        let after = card(home.path());
        assert_eq!(after.seq, before.seq + 1);
        assert_eq!(after.wake, wake);
        let budget = if platform == Platform::Ios {
            8 << 20
        } else {
            0
        };
        assert_eq!(after.nse_budget, budget);
        assert_eq!(after.features.contains(&19), background);
        core.set_push_token(service, TOKEN, "topic", false)
            .await
            .unwrap();
        assert_eq!(card(home.path()).seq, after.seq);
    }
}

#[tokio::test]
async fn a_device_with_a_push_identity_never_offers_to_guard() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer(), now()).await;
    let home = TempDir::new().unwrap();
    let core = open(home.path(), Platform::Android);
    use_relay(&core, &url).await;
    assert!(core.settings().guardian);
    assert!(card(home.path()).guardian.is_some());
    core.set_push_token(PushService::Fcm, TOKEN, "project", false)
        .await
        .unwrap();
    let after = card(home.path());
    assert!(after.guardian.is_none());
    assert!(!after.features.contains(&16));
    // Nor does a later card, with the setting still on.
    core.set_name("phone").await.unwrap();
    assert!(card(home.path()).guardian.is_none());
    assert!(!format!("{:?}", state(home.path())).contains(TOKEN));
}

#[tokio::test]
async fn a_minted_token_opens_with_the_push_secret_and_names_this_mailbox() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer(), now()).await;
    let home = TempDir::new().unwrap();
    let core = phone(home.path(), &url).await;
    let token = mint_for(&core, PEER, RELATION).await.unwrap();
    let mailbox = mailbox(home.path());
    let body = opened(token, Some(mailbox), secret, now());
    assert_eq!(body.push_token, TOKEN);
    assert_eq!((body.service, body.environment), (2, 1));
    assert_eq!(body.topic, "project");
    let relation = RELATION;
    assert_eq!(body.scope, WakeScope::Relation { mailbox, relation });
}

#[tokio::test]
async fn a_token_lasts_24_hours() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer(), now()).await;
    let home = TempDir::new().unwrap();
    let core = phone(home.path(), &url).await;
    let before = now();
    let token = mint_for(&core, PEER, RELATION).await.unwrap();
    assert!((before + DAY..=now() + DAY).contains(&token.expires));
    let body = opened(token, Some(mailbox(home.path())), secret, before);
    assert_eq!(body.expires, body.minted + DAY);
}

#[tokio::test]
async fn a_self_token_lasts_as_long_as_its_watch() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer(), now()).await;
    let home = TempDir::new().unwrap();
    let core = phone(home.path(), &url).await;
    let end = now() + 3 * DAY;
    let token = mint_self(&core, end).await.unwrap();
    assert_eq!(token.expires, end);
    assert_eq!(
        opened(token, None, secret, now()).scope,
        WakeScope::SelfToken
    );
    let long = mint_self(&core, now() + 30 * DAY).await.unwrap();
    assert!(long.expires <= now() + 7 * DAY);
    assert!(mint_self(&core, now() - 1).await.is_err());
}

#[tokio::test]
async fn a_key_list_signed_by_another_key_is_refused() {
    let secret = PushSecret::generate(1);
    let other = PushSigningKey::generate().unwrap();
    let url = relay(&secret, &other, now()).await;
    let home = TempDir::new().unwrap();
    let core = phone(home.path(), &url).await;
    let refused = mint_for(&core, PEER, RELATION).await;
    assert!(matches!(
        refused,
        Err(Error::Proto(hf_proto::Error::Rejected))
    ));
}

#[tokio::test]
async fn a_key_list_older_than_one_accepted_is_refused() {
    let secret = PushSecret::generate(1);
    let new = relay(&secret, &dev_signer(), now()).await;
    let old = relay(&secret, &dev_signer(), now() - DAY).await;
    let home = TempDir::new().unwrap();
    let core = phone(home.path(), &new).await;
    mint_for(&core, PEER, RELATION).await.unwrap();
    use_relay(&core, &old).await;
    let refused = mint_for(&core, PEER, RELATION).await;
    assert!(matches!(
        refused,
        Err(Error::Proto(hf_proto::Error::Rejected))
    ));
}

#[tokio::test]
async fn no_token_is_minted_for_a_removed_pair() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer(), now()).await;
    let home = TempDir::new().unwrap();
    let core = phone(home.path(), &url).await;
    mint_for(&core, PEER, RELATION).await.unwrap();
    core.remove_destination(PEER).await.unwrap();
    assert!(mint_for(&core, PEER, RELATION).await.is_err());
}

#[tokio::test]
async fn no_token_is_minted_for_a_person() {
    let secret = PushSecret::generate(1);
    let url = relay(&secret, &dev_signer(), now()).await;
    let home = TempDir::new().unwrap();
    let core = phone(home.path(), &url).await;
    mint_for(&core, PEER, RELATION).await.unwrap();
    let mut state = state(home.path());
    state.devices[0].kind = PairKind::Person;
    store(home.path()).save(&state).unwrap();
    assert!(mint_for(&core, PEER, RELATION).await.is_err());
}

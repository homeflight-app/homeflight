//! [`KeyringVault`] over a keyring of the test, which can be closed. One test at a time has it: the
//! keyring crate knows one keyring for the whole process.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::any::Any;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use hf_core::api::{Event, EventSink, NoSurface, Options, Platform};
use hf_core::vault::KeyVault;
use homeflight_lib::commands::CommandError;
use homeflight_lib::state::AppState;
use homeflight_lib::vault::{KeyringVault, unread};
use keyring::credential::{Credential, CredentialApi, CredentialBuilderApi};
use keyring::{Error, Result};
use tempfile::TempDir;

/// What the keyring answers, what it holds and how often it was written.
#[derive(Default)]
struct Ring {
    refuses: Option<fn() -> Error>,
    key: Option<Vec<u8>>,
    /// The key that was damaged, under its other name.
    damaged: Option<Vec<u8>>,
    writes: usize,
}

static RING: Mutex<Ring> = Mutex::new(Ring {
    refuses: None,
    key: None,
    damaged: None,
    writes: 0,
});
static TURN: Mutex<()> = Mutex::new(());

fn ring() -> MutexGuard<'static, Ring> {
    RING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// How often the keyring was written, and what it holds. `ring()` twice in one expression would wait
/// for itself.
fn written() -> (usize, Option<Vec<u8>>) {
    let ring = ring();
    (ring.writes, ring.key.clone())
}

struct Item(bool);

impl CredentialApi for Item {
    fn set_secret(&self, secret: &[u8]) -> Result<()> {
        let mut ring = ring();
        if self.0 {
            ring.damaged = Some(secret.to_vec());
            return Ok(());
        }
        ring.writes += 1;
        ring.key = Some(secret.to_vec());
        ring.refuses.map_or(Ok(()), |why| Err(why()))
    }

    fn get_secret(&self) -> Result<Vec<u8>> {
        let ring = ring();
        match ring.refuses {
            Some(why) => Err(why()),
            None => ring.key.clone().ok_or(Error::NoEntry),
        }
    }

    fn delete_credential(&self) -> Result<()> {
        Ok(())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

struct Builder;

impl CredentialBuilderApi for Builder {
    fn build(&self, _: Option<&str>, _: &str, user: &str) -> Result<Box<Credential>> {
        Ok(Box::new(Item(user == "damaged")))
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// The keyring, empty and open, for one test.
fn keyring_of_the_test() -> MutexGuard<'static, ()> {
    let turn = TURN.lock().unwrap_or_else(PoisonError::into_inner);
    keyring::set_default_credential_builder(Box::new(Builder));
    *ring() = Ring::default();
    turn
}

fn denied() -> Error {
    Error::PlatformFailure("User canceled the operation.".into())
}

fn locked() -> Error {
    Error::NoStorageAccess("SS Error: object locked".into())
}

struct Deaf;

impl EventSink for Deaf {
    fn on_event(&self, _event: Event) {}
}

fn app(home: &Path) -> AppState {
    app_with(home, KeyringVault::new(home.to_owned()))
}

fn app_with(home: &Path, vault: KeyringVault) -> AppState {
    AppState::open(Options {
        home: home.to_owned(),
        platform: Platform::Linux,
        vault: Arc::new(vault),
        events: Arc::new(Deaf),
        inbox: home.join("inbox"),
        surface: Arc::new(NoSurface),
    })
}

/// The files of `home` that hold something, but for the lock.
fn files(home: &Path) -> BTreeMap<String, Vec<u8>> {
    let all = fs::read_dir(home).unwrap().map(|entry| entry.unwrap());
    let files = all.filter(|entry| entry.file_type().unwrap().is_file());
    let read = files.map(|entry| {
        let name = entry.file_name().into_string().unwrap();
        (name, fs::read(entry.path()).unwrap())
    });
    read.filter(|(_, bytes)| !bytes.is_empty()).collect()
}

#[test]
fn a_missing_key_never_replaces_a_sealed_states_key() {
    let _turn = keyring_of_the_test();
    let home = TempDir::new().unwrap();
    let vault = KeyringVault::new(home.path().to_owned());
    assert!(vault.master_key().is_ok());
    ring().key = None;

    let sealed = home.path().join("state.sealed");
    fs::write(&sealed, b"sealed with a key that is gone").unwrap();
    let app = app(home.path());
    assert_eq!(app.device().unwrap_err().code, "keyMissing");
    assert_eq!(ring().writes, 1);
    assert_eq!(
        fs::read(&sealed).unwrap(),
        b"sealed with a key that is gone"
    );
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)] // Nothing else in its runtime takes the turn.
async fn a_keyring_that_refuses_changes_nothing_and_the_app_goes_on_once_it_opens() {
    let _turn = keyring_of_the_test();
    let home = TempDir::new().unwrap();
    let before = app(home.path());
    before.set_name("My Mac").await.unwrap();
    before.close().await;
    drop(before);
    let (state, key) = (files(home.path()), ring().key.clone());
    assert!(state.contains_key("state.sealed"));

    for refuses in [denied as fn() -> Error, locked] {
        ring().refuses = Some(refuses);
        let app = app(home.path());
        assert!(app.device().is_err());
        assert!(app.open_again().await.is_err());
        assert!(app.device().is_err());
        assert_eq!(files(home.path()), state, "the state on the disk stays");
        assert_eq!(written(), (1, key.clone()), "and its key");

        // The user lets it, and the same process goes on with what it had.
        ring().refuses = None;
        assert!(app.open_again().await.unwrap());
        assert_eq!(app.device().unwrap().name, "My Mac");
        assert!(!app.open_again().await.unwrap(), "it is open already");
        assert_eq!(written(), (1, key.clone()));
        app.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn a_first_start_that_is_refused_makes_neither_key_nor_state() {
    let _turn = keyring_of_the_test();
    let home = TempDir::new().unwrap();
    ring().refuses = Some(denied);
    let app = app(home.path());
    assert!(app.device().is_err());
    assert!(files(home.path()).is_empty());
    assert_eq!(ring().writes, 0);

    ring().refuses = None;
    assert!(app.open_again().await.unwrap());
    app.device().unwrap();
    assert_eq!(ring().writes, 1);
}

#[test]
fn no_keyring_is_said_only_where_there_may_be_none() {
    let code = |error: &Error, linux| CommandError::from(unread(error, linux)).code;
    let failed = |text: &str| Error::PlatformFailure(text.into());
    let absent = [
        failed("Unavailable"),
        failed("Zbus(MethodError(OwnedErrorName(\"org.freedesktop.DBus.Error.ServiceUnknown\")))"),
    ];
    for error in &absent {
        assert_eq!(code(error, true), "noKeyring");
        assert_eq!(code(error, false), "keyringLocked");
    }
    for linux in [true, false] {
        assert_eq!(code(&locked(), linux), "keyringLocked");
        assert_eq!(code(&Error::BadEncoding(Vec::new()), linux), "usage");
    }
    assert_eq!(code(&denied(), false), "keyringLocked");
    assert_eq!(code(&failed("Zbus(InvalidReply)"), true), "usage");
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn a_damaged_key_is_said_and_nothing_is_written_over_it() {
    let _turn = keyring_of_the_test();
    let home = TempDir::new().unwrap();
    let before = app(home.path());
    before.set_name("My Mac").await.unwrap();
    before.close().await;
    drop(before);
    let (state, good) = (files(home.path()), ring().key.clone());

    // Not base64, base64 of another length, and nothing.
    for bad in ["not base64!", "c2hvcnQ=", ""] {
        ring().key = Some(bad.as_bytes().to_vec());
        let app = app(home.path());
        let error = app.device().unwrap_err();
        assert_eq!(error.code, "keyDamaged", "{bad:?}");
        assert_eq!(error.message, "the key in the system keyring is damaged");
        assert!(app.open_again().await.is_err());
        assert_eq!(files(home.path()), state, "{bad:?}");
        assert_eq!(written(), (1, Some(bad.as_bytes().to_vec())), "{bad:?}");
    }

    ring().key = good;
    assert_eq!(app(home.path()).device().unwrap().name, "My Mac");
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn a_sealed_state_whose_key_is_gone_stays_refused_and_is_left_as_it_was() {
    let _turn = keyring_of_the_test();
    let home = TempDir::new().unwrap();
    let before = app(home.path());
    before.set_name("My Mac").await.unwrap();
    before.close().await;
    drop(before);
    let state = files(home.path());
    ring().key = None;

    let app = app(home.path());
    assert_eq!(app.device().unwrap_err().code, "keyMissing");
    assert_eq!(app.open_again().await.unwrap_err().code, "keyMissing");
    assert_eq!(app.set_name("Other").await.unwrap_err().code, "keyMissing");
    assert_eq!(files(home.path()), state);
    assert_eq!(written(), (1, None), "no other key was made");
}

/// A home whose device is called "My Mac", and its files.
async fn used() -> (TempDir, BTreeMap<String, Vec<u8>>) {
    let home = TempDir::new().unwrap();
    let before = app(home.path());
    before.set_name("My Mac").await.unwrap();
    before.close().await;
    drop(before);
    let state = files(home.path());
    (home, state)
}

/// The files of the only state put aside in `home`.
fn aside(home: &Path) -> BTreeMap<String, Vec<u8>> {
    let all = fs::read_dir(home).unwrap().map(|entry| entry.unwrap());
    let mut aside = all.filter(|e| e.file_name().to_string_lossy().starts_with("before-"));
    let dir = aside.next().unwrap().path();
    assert!(aside.next().is_none());
    files(&dir)
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn starting_over_puts_aside_what_cannot_be_opened_and_makes_another_device() {
    let _turn = keyring_of_the_test();
    // The key is gone, it is damaged, or it is another one.
    for key in [
        None,
        Some("not base64!"),
        Some("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
    ] {
        *ring() = Ring::default();
        let (home, state) = used().await;
        ring().key = key.map(|key| key.as_bytes().to_vec());
        let app = app(home.path());
        let code = app.device().unwrap_err().code;
        assert_eq!(
            code,
            if key.is_none() {
                "keyMissing"
            } else {
                "keyDamaged"
            }
        );

        app.start_over().await.unwrap();
        assert_ne!(app.device().unwrap().name, "My Mac", "{key:?}");
        let kept = aside(home.path());
        assert_eq!(
            kept.get("state.sealed"),
            state.get("state.sealed"),
            "{key:?}"
        );
        let damaged = ring().damaged.clone();
        let expected = key.filter(|key| key.contains('!'));
        assert_eq!(damaged.as_deref(), expected.map(str::as_bytes), "kept too");
        app.close().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn nothing_starts_over_that_may_still_open() {
    let _turn = keyring_of_the_test();
    let (home, state) = used().await;
    ring().refuses = Some(locked);
    let app = app(home.path());
    assert_eq!(app.start_over().await.unwrap_err().code, "usage");
    assert_eq!(files(home.path()), state);
    ring().refuses = None;
    assert!(app.open_again().await.unwrap());
    assert_eq!(app.start_over().await.unwrap_err().code, "usage");
    assert_eq!(app.device().unwrap().name, "My Mac");
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn the_start_does_not_wait_for_the_password_of_a_closed_keyring() {
    let _turn = keyring_of_the_test();
    let (home, _) = used().await;
    // One that is asked would answer: the start must not ask it.
    let vault = KeyringVault::patient(home.path().to_owned(), || Some(true));
    let app = app_with(home.path(), vault);
    assert_eq!(app.device().unwrap_err().code, "keyringLocked");
    assert!(!app.runs());
    assert!(app.open_again().await.unwrap());
    assert!(app.runs());
    assert_eq!(app.device().unwrap().name, "My Mac");
    app.close().await;
    drop(app);
    for open in [|| Some(false), || None] {
        let vault = KeyringVault::patient(home.path().to_owned(), open);
        let app = app_with(home.path(), vault);
        assert_eq!(app.device().unwrap().name, "My Mac");
        app.close().await;
    }
}

#[test]
fn a_disk_that_fails_is_not_a_key_that_is_lost() {
    let _turn = keyring_of_the_test();
    let place = TempDir::new().unwrap();
    // A file where the home should be.
    let home = place.path().join("home");
    fs::write(&home, b"").unwrap();
    assert_eq!(app(&home).device().unwrap_err().code, "io");
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::await_holding_lock)]
async fn a_key_that_came_back_is_used_instead_of_starting_over() {
    let _turn = keyring_of_the_test();
    let (home, _) = used().await;
    let key = ring().key.take();
    let app = app(home.path());
    assert_eq!(app.device().unwrap_err().code, "keyMissing");
    ring().key = key;
    app.start_over().await.unwrap();
    assert_eq!(app.device().unwrap().name, "My Mac");
}

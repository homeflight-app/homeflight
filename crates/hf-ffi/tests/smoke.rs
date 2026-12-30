//! The exported functions, called from Rust.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use hf_ffi::{
    DestinationKind, EventCallback, FfiError, FfiEvent, HfCore, InviteBy, NoteInput, PairStart,
    PairingStep, PushShown, SendState, SurfaceCallback, VaultCallback, WaitReason,
};

use common::{Phone, phone, start_relay};

struct Vault;

impl VaultCallback for Vault {
    fn master_key(&self) -> Result<Vec<u8>, FfiError> {
        Ok(vec![7; 32])
    }
}

/// Keeps the codes of what it hears, and then fails, which must change nothing.
struct Events(Arc<Mutex<Vec<&'static str>>>);

impl EventCallback for Events {
    fn on_event(&self, event: FfiEvent) -> Result<(), FfiError> {
        if matches!(event, FfiEvent::Device) {
            self.0.lock().unwrap().push("device");
        }
        panic!("the app broke")
    }
}

struct Surface;

impl SurfaceCallback for Surface {
    fn locked(&self) -> Result<bool, FfiError> {
        Ok(true)
    }

    fn focused(&self) -> Result<bool, FfiError> {
        Ok(false)
    }
}

fn open_with(
    home: &Path,
    vault: impl VaultCallback + 'static,
    events: &Arc<Mutex<Vec<&'static str>>>,
) -> Result<Arc<HfCore>, FfiError> {
    HfCore::open(
        home.join("state").to_string_lossy().into_owned(),
        home.join("inbox").to_string_lossy().into_owned(),
        6,
        Box::new(vault),
        Box::new(Events(Arc::clone(events))),
        Box::new(Surface),
    )
}

fn parts(error: FfiError) -> (String, String) {
    let FfiError::Failed { code, detail } = error;
    (code, detail)
}

#[tokio::test]
async fn open_set_name_device() {
    let home = tempfile::tempdir().unwrap();
    let core = open_with(home.path(), Vault, &Arc::default()).unwrap();
    assert_eq!(core.device().platform, 6);
    core.set_name("Ana's phone".into()).await.unwrap();
    assert_eq!(core.device().name, "Ana's phone");
    let mut settings = core.settings();
    settings.open_links = true;
    core.set_settings(settings).await.unwrap();
    assert!(core.settings().open_links);
    assert!(!core.diagnostics().relay_connected);
}

#[tokio::test]
async fn events_reach_the_callback() {
    let home = tempfile::tempdir().unwrap();
    let events = Arc::default();
    let core = open_with(home.path(), Vault, &events).unwrap();
    core.set_name("Phone".into()).await.unwrap();
    assert_eq!(*events.lock().unwrap(), ["device"]);
}

#[tokio::test]
async fn an_engine_error_becomes_code_and_message() {
    let home = tempfile::tempdir().unwrap();
    let core = open_with(home.path(), Vault, &Arc::default()).unwrap();
    let (kind, text) = parts(core.set_name(String::new()).await.unwrap_err());
    assert_eq!(kind, "usage");
    assert_eq!(text, "not allowed in this state");

    // A home that is a file: the message does not name it.
    let file = home.path().join("secret-name");
    std::fs::write(&file, b"").unwrap();
    let error = open_with(&file, Vault, &Arc::default()).err().unwrap();
    assert!(!format!("{error} {error:?}").contains("secret-name"));
    assert_eq!(parts(error).0, "io");
}

#[test]
fn a_vault_that_fails_is_an_error_without_its_text() {
    struct Panics;
    impl VaultCallback for Panics {
        fn master_key(&self) -> Result<Vec<u8>, FfiError> {
            panic!("/data/secret")
        }
    }
    struct Throws;
    impl VaultCallback for Throws {
        fn master_key(&self) -> Result<Vec<u8>, FfiError> {
            Err(FfiError::Failed {
                code: "secret".into(),
                detail: "/data/secret".into(),
            })
        }
    }
    struct Short;
    impl VaultCallback for Short {
        fn master_key(&self) -> Result<Vec<u8>, FfiError> {
            Ok(vec![7; 31])
        }
    }
    let home = tempfile::tempdir().unwrap();
    for error in [
        open_with(home.path(), Panics, &Arc::default()).err(),
        open_with(home.path(), Throws, &Arc::default()).err(),
        open_with(home.path(), Short, &Arc::default()).err(),
    ] {
        let error = error.unwrap();
        assert!(!format!("{error} {error:?}").contains("secret"));
        assert_eq!(parts(error).0, "io");
    }
}

#[tokio::test]
async fn on_push_with_garbage_is_fixed() {
    let home = tempfile::tempdir().unwrap();
    let core = open_with(home.path(), Vault, &Arc::default()).unwrap();
    for garbage in [Vec::new(), vec![0xff; 16], vec![0; 2701]] {
        assert!(matches!(core.on_push(garbage).await, PushShown::Fixed));
    }
}

#[tokio::test]
async fn receive_now_from_outside() {
    let home = tempfile::tempdir().unwrap();
    let core = open_with(home.path(), Vault, &Arc::default()).unwrap();
    assert_eq!(core.receive_now(0).await, 0);
    let call = core.receive_now(1);
    let within = tokio::time::timeout(std::time::Duration::from_secs(5), call);
    assert_eq!(within.await.unwrap(), 0);
}

/// Every file under `dir` and its content.
fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(files(&path));
        } else {
            let bytes = std::fs::read(&path).unwrap();
            all.push((path, bytes));
        }
    }
    all
}

#[tokio::test]
async fn push_shown_works_with_no_core_open() {
    let home = tempfile::tempdir().unwrap();
    let state = home.path().join("state");
    drop(open_with(home.path(), Vault, &Arc::default()).unwrap());
    let before = files(home.path());
    let unreadable = Box::new(Vault);
    let shown = hf_ffi::push_shown(
        state.to_string_lossy().into_owned(),
        unreadable,
        vec![0xff; 16],
    )
    .await;
    assert!(matches!(shown, PushShown::Fixed));
    assert_eq!(files(home.path()), before);
    // A home that does not exist yet is not made.
    let empty = tempfile::tempdir().unwrap();
    let shown = hf_ffi::push_shown(
        empty.path().join("state").to_string_lossy().into_owned(),
        Box::new(Vault),
        Vec::new(),
    )
    .await;
    assert!(matches!(shown, PushShown::Fixed));
    assert_eq!(std::fs::read_dir(empty.path()).unwrap().count(), 0);
}

fn invite(by: InviteBy) -> PairStart {
    PairStart::InvitePerson {
        by,
        folder: None,
        name_hint: "Ana".into(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_person_through_the_ffi_shows_a_link() {
    let url = start_relay().await;
    let home = tempfile::tempdir().unwrap();
    let mut a = phone(home.path().join("a"), "a", &url).await;
    let id = a.core.pair_start(invite(InviteBy::Link)).await.unwrap();
    let PairingStep::ShowLink { link } = a.step().await else {
        panic!("no link to show");
    };
    let waiting = a.core.invitations().remove(0);
    assert_eq!((waiting.id, waiting.link), (id.clone(), link));
    assert_eq!(waiting.name_hint, "Ana");
    a.core.pair_cancel(id);
    assert!(a.core.invitations().is_empty());
}

/// `a` invites by numbers and `b`, another person's phone, joins with them.
async fn people(url: &str, home: &Path) -> (Phone, Phone) {
    let mut a = phone(home.join("a"), "a", url).await;
    let mut b = phone(home.join("b"), "b", url).await;
    let a_id = a.core.pair_start(invite(InviteBy::Code)).await.unwrap();
    let PairingStep::ShowCode { code } = a.step().await else {
        panic!("no code to show");
    };
    let join = PairStart::JoinPersonCode { code };
    let b_id = b.core.pair_start(join).await.unwrap();
    for (phone, id) in [(&mut a, a_id), (&mut b, b_id)] {
        let step = phone.step().await;
        assert!(matches!(step, PairingStep::Emojis { person: true, .. }));
        phone.core.pair_confirm(id, true);
    }
    for phone in [&mut a, &mut b] {
        assert!(matches!(phone.step().await, PairingStep::Paired { .. }));
    }
    (a, b)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_joins_by_a_persons_numbers() {
    let url = start_relay().await;
    let home = tempfile::tempdir().unwrap();
    let (a, b) = people(&url, home.path()).await;
    for (phone, name) in [(&a, "Ana"), (&b, "a")] {
        let found = phone.core.destinations().remove(0);
        assert!(matches!(found.kind, DestinationKind::Person));
        assert_eq!((found.name.as_str(), found.ended), (name, false));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn first_send_event_and_accept() {
    let url = start_relay().await;
    let home = tempfile::tempdir().unwrap();
    let (a, mut b) = people(&url, home.path()).await;
    a.core.start().await;
    b.core.start().await;
    let to = a.core.destinations()[0].id.clone();
    let note = NoteInput::Text { text: "hi".into() };
    let sent = a.core.send_note(to, note).await.unwrap();
    let (id, from, count) = b
        .hear(|event| match event {
            FfiEvent::FirstSend {
                id, from, count, ..
            } => Some((id, from, count)),
            _ => None,
        })
        .await;
    assert_eq!((id.as_str(), count), (sent.as_str(), 1));
    assert_eq!(from, b.core.destinations()[0].id);
    // One not answered yet is no history.
    b.core.clear_history().await.unwrap();
    assert!(matches!(
        b.core.transfers()[0].state,
        SendState::Waiting {
            reason: WaitReason::Accept
        }
    ));
    b.core.accept_first(id.clone(), true).await.unwrap();
    let got = b.transfer(|t| t.id == id && t.note.is_some()).await;
    assert_eq!(got.note.and_then(|n| n.text).as_deref(), Some("hi"));
    assert!(b.core.accept_first(id, true).await.is_err());
    a.core.stop().await;
    b.core.stop().await;
}

//! Two engines paired through an in-process relay, driven only by the exported functions.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hf_ffi::{
    ByteSourceCallback, DestinationKind, FfiError, FfiEvent, FfiFile, HfCore, NoteInput, PairStart,
    PairingStep, PushService, SendState,
};
use tempfile::TempDir;
use tokio::sync::mpsc;

use common::{Events, Phone, Surface, Vault, phone, start_relay};

/// Two phones, paired by code. The `TempDir` holds their homes.
async fn paired() -> (Phone, Phone, TempDir) {
    let url = start_relay().await;
    let tmp = TempDir::new().unwrap();
    let mut a = phone(tmp.path().join("a"), "a", &url).await;
    let mut b = phone(tmp.path().join("b"), "b", &url).await;
    let a_id = a.core.pair_start(PairStart::InviteOwnCode).await.unwrap();
    let PairingStep::ShowCode { code } = a.step().await else {
        panic!("no code to show");
    };
    let join = PairStart::JoinCode { code };
    let b_id = b.core.pair_start(join).await.unwrap();
    for (phone, id) in [(&mut a, a_id), (&mut b, b_id)] {
        assert!(matches!(phone.step().await, PairingStep::Emojis { .. }));
        phone.core.pair_confirm(id, true);
    }
    for phone in [&mut a, &mut b] {
        assert!(matches!(phone.step().await, PairingStep::Paired { .. }));
    }
    (a, b, tmp)
}

/// [`paired`], both running.
async fn started() -> (Phone, Phone, TempDir) {
    let (a, b, tmp) = paired().await;
    a.core.start().await;
    b.core.start().await;
    (a, b, tmp)
}

/// Gives `data` in small pieces.
struct Bytes(Vec<u8>);

impl ByteSourceCallback for Bytes {
    fn read(&self, offset: i64, max: i32) -> Result<Vec<u8>, FfiError> {
        let start = usize::try_from(offset).unwrap().min(self.0.len());
        let max = usize::try_from(max).unwrap().min(300_000);
        let end = self.0.len().min(start + max);
        Ok(self.0[start..end].to_vec())
    }
}

fn file(name: &str, size: i64, reader: impl ByteSourceCallback + 'static) -> FfiFile {
    FfiFile {
        name: name.into(),
        size,
        modified: 1_700_000_000,
        media_type: "video/mp4".into(),
        reader: Arc::new(reader),
    }
}

fn code(error: FfiError) -> String {
    let FfiError::Failed { code, .. } = error;
    code
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_through_the_ffi() {
    let (a, b, _tmp) = paired().await;
    let found = a.core.destinations();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name, "b");
    assert!(matches!(found[0].kind, DestinationKind::OwnDevice));
    let id = found[0].id.clone();
    a.core
        .rename_destination(id.clone(), "Tablet".into())
        .await
        .unwrap();
    assert_eq!(a.core.destinations()[0].name, "Tablet");
    let forecast = a.core.forecast(id.clone(), 10).await.unwrap();
    assert!(!forecast.blocked && !forecast.phrases.is_empty());
    let error = a.core.forecast(id.clone(), -1).await.err().unwrap();
    assert_eq!(code(error), "usage");
    a.core.remove_destination(id).await.unwrap();
    assert!(a.core.destinations().is_empty());
    a.core
        .set_push_token(PushService::Fcm, "token".into(), "project".into(), false)
        .await
        .unwrap();
    b.core.pair_cancel("none".into());
}

#[tokio::test(flavor = "multi_thread")]
async fn send_files_from_a_callback_stream() {
    let (a, mut b, _tmp) = started().await;
    let data: Vec<u8> = (0..3_000_005u32).map(|i| (i % 251) as u8).collect();
    let size = i64::try_from(data.len()).unwrap();
    let to = a.core.destinations()[0].id.clone();
    let video = file("video.mp4", size, Bytes(data.clone()));
    let id = a.core.send_files(to, vec![video]).await.unwrap();
    let got = b.received().await;
    assert_eq!((got.id.as_str(), got.bytes), (id.as_str(), size));
    let path = PathBuf::from(got.path.unwrap()).join("video.mp4");
    assert_eq!(fs::read(path).unwrap(), data);
    let sent = a.core.transfers().remove(0);
    assert!(!sent.can_retry);
    assert_eq!(code(a.core.retry(id.clone()).await.unwrap_err()), "usage");
    a.core.stop().await;
    b.core.stop().await;
}

/// What a phone shows as the size of a row, on both sides.
#[tokio::test(flavor = "multi_thread")]
async fn the_bytes_of_a_transfer_are_the_sum_of_its_files() {
    let (a, mut b, _tmp) = started().await;
    let to = a.core.destinations()[0].id.clone();
    let sizes = [3_i64, 0, 70_000];
    let files = sizes.iter().enumerate().map(|(n, size)| {
        let data = vec![7; usize::try_from(*size).unwrap()];
        file(&format!("{n}.jpg"), *size, Bytes(data))
    });
    let files = files.collect();
    a.core.send_files(to, files).await.unwrap();
    let got = b.received().await;
    let sent = a.core.transfers().remove(0);
    assert_eq!((got.names.len(), got.bytes), (3, 70_003));
    assert_eq!((sent.names.len(), sent.bytes), (3, 70_003));
    a.core.stop().await;
    b.core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn received_stored_marks_the_record() {
    let (a, mut b, _tmp) = started().await;
    let to = a.core.destinations()[0].id.clone();
    let photo = file("photo", 3, Bytes(b"abc".to_vec()));
    a.core.send_files(to, vec![photo]).await.unwrap();
    let got = b.received().await;
    assert!(got.path.is_some());
    // Cleared now, nothing would say that the file in the inbox is still to be moved.
    b.core.clear_history().await.unwrap();
    assert_eq!(b.core.transfers().len(), 1);
    b.core.received_stored(got.id.clone()).await;
    let told = b.transfer(|t| t.path.is_none()).await;
    assert_eq!(told.id, got.id);
    b.core.received_stored("none".into()).await;
    a.core.stop().await;
    b.core.stop().await;
    let home = b.home.clone();
    drop(b);
    // The stopped engine lets go of its home once its tasks have ended.
    let again = async {
        loop {
            if let Ok(core) = HfCore::open(
                home.join("state").to_string_lossy().into_owned(),
                home.join("inbox").to_string_lossy().into_owned(),
                6,
                Box::new(Vault),
                Box::new(Events(mpsc::unbounded_channel().0)),
                Box::new(Surface),
            ) {
                return core;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let again = tokio::time::timeout(Duration::from_secs(20), again).await;
    let listed = again.unwrap().transfers().remove(0);
    assert_eq!((listed.id, listed.path), (got.id, None));
}

/// The iPhone's shell knows of a file in the inbox by the list alone: its row stays until the file is saved,
/// turned off after it arrived or before.
#[tokio::test(flavor = "multi_thread")]
async fn without_a_history_what_arrived_stays_until_the_phone_has_saved_it() {
    let (a, mut b, _tmp) = started().await;
    let to = a.core.destinations()[0].id.clone();
    for name in ["before", "after"] {
        let photo = file(name, 3, Bytes(b"abc".to_vec()));
        a.core.send_files(to.clone(), vec![photo]).await.unwrap();
        let got = b.received().await;
        let mut off = b.core.settings();
        off.keep_history = false;
        b.core.set_settings(off).await.unwrap();
        let listed = b.core.transfers();
        assert_eq!(listed.len(), 1, "{name}");
        assert!(listed[0].id == got.id && listed[0].path.is_some());
        b.core.received_stored(got.id).await;
        assert!(b.core.transfers().is_empty(), "{name}");
        b.hear(|event| matches!(event, FfiEvent::History).then_some(()))
            .await;
    }
    a.core.stop().await;
    b.core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn clear_history_through_the_ffi() {
    let (a, mut b, _tmp) = started().await;
    let to = a.core.destinations()[0].id.clone();
    let photo = file("photo", 3, Bytes(b"abc".to_vec()));
    a.core.send_files(to, vec![photo]).await.unwrap();
    let got = b.received().await;
    b.core.received_stored(got.id).await;
    b.core.clear_history().await.unwrap();
    b.hear(|event| matches!(event, FfiEvent::History).then_some(()))
        .await;
    assert!(b.core.transfers().is_empty());
    a.core.stop().await;
    b.core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_throws_or_panics_fails_only_that_send() {
    struct Throws;
    impl ByteSourceCallback for Throws {
        fn read(&self, _: i64, _: i32) -> Result<Vec<u8>, FfiError> {
            Err(FfiError::Failed {
                code: "secret".into(),
                detail: "/data/secret".into(),
            })
        }
    }
    struct Panics;
    impl ByteSourceCallback for Panics {
        fn read(&self, _: i64, _: i32) -> Result<Vec<u8>, FfiError> {
            panic!("/data/secret")
        }
    }
    let (a, b, _tmp) = started().await;
    let to = a.core.destinations()[0].id.clone();
    for bad in [file("x", 1, Throws), file("y", 1, Panics)] {
        let error = a.core.send_files(to.clone(), vec![bad]).await.unwrap_err();
        assert!(!error.to_string().contains("secret"));
    }
    let negative = file("z", -1, Bytes(Vec::new()));
    let error = a.core.send_files(to, vec![negative]).await.unwrap_err();
    assert_eq!(code(error), "usage");
    let sent = a.core.transfers();
    assert_eq!(sent.len(), 2);
    assert!(
        sent.iter()
            .all(|t| matches!(t.state, SendState::Failed { .. }))
    );
    a.core.stop().await;
    b.core.stop().await;
}

/// Never answers until the test lets go of the other end.
struct Hangs(std::sync::Mutex<std::sync::mpsc::Receiver<()>>);

impl ByteSourceCallback for Hangs {
    fn read(&self, _: i64, _: i32) -> Result<Vec<u8>, FfiError> {
        let _ = self.0.lock().unwrap().recv();
        Ok(Vec::new())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_read_that_hangs_ends_with_cancel() {
    let (mut a, b, _tmp) = started().await;
    let to = a.core.destinations()[0].id.clone();
    let (release, held) = std::sync::mpsc::channel();
    let hung = file("x", 1, Hangs(std::sync::Mutex::new(held)));
    let core = Arc::clone(&a.core);
    let sending = tokio::spawn(async move { core.send_files(to, vec![hung]).await });
    let listed = a.transfer(|_| true).await;
    a.core.cancel(listed.id).await.unwrap();
    let ended = tokio::time::timeout(Duration::from_secs(20), sending).await;
    assert!(ended.unwrap().unwrap().is_err());
    drop(release);
    a.core.stop().await;
    b.core.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_note_arrives_with_its_link() {
    let (a, mut b, _tmp) = started().await;
    let to = a.core.destinations()[0].id.clone();
    let note = NoteInput::Link {
        url: "https://example.org/a".into(),
    };
    let id = a.core.send_note(to, note).await.unwrap();
    let got = b.received().await;
    let host = got.note.and_then(|n| n.link_host);
    assert_eq!(host.as_deref(), Some("example.org"));
    let link = b.core.note_link(id);
    assert_eq!(link.as_deref(), Some("https://example.org/a"));
    a.core.stop().await;
    b.core.stop().await;
}

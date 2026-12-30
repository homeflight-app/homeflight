//! Destination folders: an own device's files land where it asked.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};

use common::{Relay, delivered, options, paired_cores, until};
use hf_core::api::{Core, FileSource, Transfer};

/// A new directory `name` next to the homes.
fn dir(relay: &Relay, name: &str) -> PathBuf {
    let path = relay.homes.path().join(name);
    std::fs::create_dir(&path).unwrap();
    path
}

/// `b` sends a file to `to` until it is delivered; returns the send's id and what `a` was told.
async fn send_to(b: &Core, relay: &mut Relay, to: &str) -> (String, Transfer) {
    let file = relay.homes.path().join("one.txt");
    std::fs::write(&file, b"hello").unwrap();
    let id = b.send_files(to, vec![FileSource::Path(file)]).await;
    let id = id.unwrap();
    let received = relay.a_events.transfer().await;
    until(b, &id, delivered).await;
    (id, received)
}

fn assert_landed(transfer: &Transfer, dir: &Path, folder: Option<&str>) {
    let dir = dir.canonicalize().unwrap();
    let path = transfer.path.as_deref().map(|p| p.canonicalize().unwrap());
    assert_eq!(path.as_deref(), Some(dir.as_path()));
    assert_eq!(transfer.folder.as_deref(), folder);
    assert_eq!(std::fs::read(dir.join("one.txt")).unwrap(), b"hello");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_to_a_folder_lands_in_it() {
    let (a, b, mut relay) = paired_cores().await;
    let photos = dir(&relay, "photos");
    let folder = a.add_folder(photos.clone(), "photos").await.unwrap();
    a.start().await;
    b.start().await;
    let (id, received) = send_to(&b, &mut relay, &format!("a/{}", folder.id)).await;
    assert_landed(&received, &photos, Some("photos"));
    assert!(!photos.join(".homeflight-partial").exists());
    let sent = b.transfers().into_iter().find(|t| t.id == id).unwrap();
    assert!(sent.peer.ends_with(&format!("/{}", folder.id)), "{sent:?}");
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_folder_lands_in_the_inbox() {
    let (a, b, mut relay) = paired_cores().await;
    a.add_folder(dir(&relay, "photos"), "photos").await.unwrap();
    a.start().await;
    b.start().await;
    let to = format!("a/{}", "00".repeat(16));
    let (_, received) = send_to(&b, &mut relay, &to).await;
    assert_landed(&received, &relay.homes.path().join("a/inbox"), None);
    a.stop().await;
    b.stop().await;
}

/// A lone `Core` and a directory beside its home.
fn alone() -> (Core, tempfile::TempDir) {
    let tmp = tempfile::TempDir::new().unwrap();
    let core = Core::open(options(&tmp.path().join("home")).0).unwrap();
    std::fs::create_dir(tmp.path().join("docs")).unwrap();
    (core, tmp)
}

#[tokio::test]
async fn removing_a_folder_keeps_its_files() {
    let (core, tmp) = alone();
    let docs = tmp.path().join("docs");
    std::fs::write(docs.join("kept.txt"), b"kept").unwrap();
    let folder = core.add_folder(docs.clone(), "docs").await.unwrap();
    assert_eq!(core.folders(), std::slice::from_ref(&folder));
    core.remove_folder(&folder.id).await.unwrap();
    assert!(core.folders().is_empty());
    assert_eq!(std::fs::read(docs.join("kept.txt")).unwrap(), b"kept");
    assert!(core.remove_folder(&folder.id).await.is_err());
}

#[tokio::test]
async fn a_duplicate_label_is_refused() {
    let (core, tmp) = alone();
    let docs = tmp.path().join("docs");
    core.add_folder(docs.clone(), "docs").await.unwrap();
    assert!(core.add_folder(docs.clone(), "docs").await.is_err());
    assert_eq!(core.folders().len(), 1);
    for label in [String::new(), "a".repeat(65)] {
        assert!(core.add_folder(docs.clone(), &label).await.is_err());
    }
}

#[tokio::test]
async fn a_folder_that_is_not_a_directory_is_refused() {
    let (core, tmp) = alone();
    let file = tmp.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    assert!(core.add_folder(file, "file").await.is_err());
    let missing = tmp.path().join("missing");
    assert!(core.add_folder(missing, "missing").await.is_err());
    assert!(core.folders().is_empty());
}

//! Own devices learn each other's folders, and what there is to send to.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use common::{Relay, Steps, device, join_by_code, options, paired_cores};
use hf_core::api::{Core, DestinationKind, FileSource, PairingStep};
use hf_core::control::{self, Reply};
use hf_core::report::Report;
use hf_core::state::{FileStore, Home, State, Store};
use hf_core::vault::FileVault;
use hf_proto::control::Folders;

/// A new directory `name` next to the homes.
fn dir(relay: &Relay, name: &str) -> PathBuf {
    let path = relay.homes.path().join(name);
    std::fs::create_dir(&path).unwrap();
    path
}

fn store(home: &Path) -> FileStore {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault)
}

fn state_of(relay: &Relay, name: &str) -> State {
    store(&relay.homes.path().join(name)).load().unwrap()
}

async fn wait_for(what: &str, done: impl Fn() -> bool) {
    let waited = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_mins(1), waited).await;
    assert!(waited.is_ok(), "{what} never happened");
}

/// The folder labels `core` offers, sorted.
fn folders_seen(core: &Core) -> Vec<String> {
    let all = core.destinations().into_iter();
    let mut labels: Vec<String> = all.filter_map(|d| d.folder).collect();
    labels.sort();
    labels
}

/// Nobody reads what the send says.
struct Quiet;

impl Report for Quiet {
    fn say(&self, _: &str) {}
    fn result(&self, _: &serde_json::Value, _: &str) {}
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_folder_reaches_the_paired_device() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let photos = dir(&relay, "photos");
    a.add_folder(photos.clone(), "photos").await.unwrap();
    wait_for("the folder", || folders_seen(&b) == ["photos"]).await;

    // `hf-cli send --folder` names it by its label.
    b.stop().await;
    let file = relay.homes.path().join("one.txt");
    std::fs::write(&file, b"hello").unwrap();
    let home = Home::open(Some(relay.homes.path().join("b")));
    let request = hf_core::send::SendRequest {
        paths: vec![file],
        to: Some("a".into()),
        folder: Some("photos".into()),
        via: hf_core::send::Via::Auto,
        resume: None,
        retry_for: 30,
    };
    let sent = Box::pin(hf_core::send::send(&home, &Quiet, request)).await;
    sent.unwrap();
    let received = relay.a_events.transfer().await;
    assert_eq!(received.folder.as_deref(), Some("photos"));
    assert_eq!(std::fs::read(photos.join("one.txt")).unwrap(), b"hello");
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn destinations_lists_one_entry_per_folder() {
    let (a, b, relay) = paired_cores().await;
    let bare = b.destinations();
    assert_eq!(bare.len(), 1);
    assert_eq!(bare[0].kind, DestinationKind::OwnDevice);
    assert_eq!((bare[0].name.as_str(), bare[0].id.len()), ("a", 64));
    a.add_folder(dir(&relay, "docs"), "docs").await.unwrap();
    a.add_folder(dir(&relay, "music"), "music").await.unwrap();
    b.start().await;
    a.start().await;
    wait_for("both folders", || folders_seen(&b) == ["docs", "music"]).await;
    let all = b.destinations();
    assert_eq!(all.len(), 2, "{all:?}");
    for entry in &all {
        assert_eq!(entry.kind, DestinationKind::OwnFolder);
        assert!(entry.id.starts_with(&format!("{}/", bare[0].id)));
    }
    b.rename_destination(&all[0].id, "Desk").await.unwrap();
    assert!(b.destinations().iter().all(|d| d.name == "Desk"));
    assert!(b.rename_destination("00", "x").await.is_err());
    for folder in a.folders() {
        a.remove_folder(&folder.id).await.unwrap();
    }
    wait_for("no folder", || folders_seen(&b).is_empty()).await;
    assert_eq!(b.destinations()[0].kind, DestinationKind::OwnDevice);
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_list_is_ignored() {
    let (a, b, relay) = paired_cores().await;
    a.start().await;
    b.add_folder(dir(&relay, "new"), "new").await.unwrap();
    b.start().await;
    wait_for("the folder", || folders_seen(&a) == ["new"]).await;
    b.stop().await;

    // `b` goes back to an earlier list.
    let mut old = state_of(&relay, "b");
    old.folders[0].label = "old".into();
    old.folders_issued = 1;
    old.devices[0].folders_told = 0;
    store(&relay.homes.path().join("b")).save(&old).unwrap();
    b.start().await;
    wait_for("its delivery", || {
        state_of(&relay, "b").devices[0].folders_told == 1
    })
    .await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(folders_seen(&a), ["new"]);
    a.stop().await;
    b.stop().await;
}

/// `b` says its list as every version does, never dating it again, first with its clock ahead.
#[tokio::test(flavor = "multi_thread")]
async fn a_list_dated_in_the_future_is_taken_and_does_not_block_later_ones() {
    let (a, b, relay) = paired_cores().await;
    let ahead = hf_core::state::now() + 3 * 24 * 3600;
    let dated = |label: &str, issued: u64| {
        let mut state = state_of(&relay, "b");
        state.folders[0].label = label.into();
        state.folders_issued = issued;
        (
            state.devices[0].folders_told,
            state.devices[0].folders_confirmed,
        ) = (0, 0);
        store(&relay.homes.path().join("b")).save(&state).unwrap();
    };
    let confirmed = || state_of(&relay, "b").devices[0].folders_confirmed;
    b.add_folder(dir(&relay, "f"), "f").await.unwrap();
    a.start().await;
    let now = hf_core::state::now();
    // The clock is right again: the next change is one more than the last; a new home says the time it is.
    for (label, issued) in [("ahead", ahead), ("next", ahead + 1), ("now", now)] {
        dated(label, issued);
        b.start().await;
        wait_for(label, || folders_seen(&a) == [label]).await;
        wait_for("its `ack`", || confirmed() == issued).await;
        b.stop().await;
    }
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn folders_from_a_stranger_are_dropped() {
    let (_a, _b, relay) = paired_cores().await;
    let (mut a, b) = (state_of(&relay, "a"), state_of(&relay, "b"));
    let now = hf_core::state::now();
    let to_a = hf_core::peer::find(&b, "a", now).unwrap();
    let list = Reply::Folders(Folders {
        issued: now,
        ..Folders::default()
    });
    let (_, head) = control::seal(&b, &to_a, &list, now).unwrap();
    assert_eq!(control::open(&a, &head, now).unwrap().1, list);
    a.devices.clear();
    assert!(control::open(&a, &head, now).is_err());
}

/// Pairs `a` with a new device `name`.
async fn pair_new(a: &Core, a_steps: &mut Steps, relay: &Relay, name: &str) -> Core {
    let home = relay.homes.path().join(name);
    let (other, mut steps) = device(&home, name, &relay.server.url).await;
    let (a_id, id) = join_by_code(a, a_steps, &other).await;
    for (core, id, steps) in [(a, a_id, &mut *a_steps), (&other, id, &mut steps)] {
        assert!(matches!(steps.next().await, PairingStep::Emojis { .. }));
        core.pair_confirm(&id, true);
    }
    for steps in [a_steps, &mut steps] {
        assert!(matches!(steps.next().await, PairingStep::Paired { .. }));
    }
    other
}

#[tokio::test(flavor = "multi_thread")]
async fn destinations_are_sorted_by_last_use() {
    let (a, _b, mut relay) = paired_cores().await;
    let url = relay.server.url.clone();
    let mut steps = std::mem::replace(
        &mut relay.a_events,
        device(&relay.homes.path().join("x"), "x", &url).await.1,
    );
    let _c = pair_new(&a, &mut steps, &relay, "c").await;
    let file = relay.homes.path().join("one.txt");
    std::fs::write(&file, b"hello").unwrap();
    a.start().await;
    let names = || -> Vec<String> { a.destinations().into_iter().map(|d| d.name).collect() };
    for (to, order) in [("c", ["c", "b"]), ("b", ["b", "c"])] {
        tokio::time::sleep(Duration::from_millis(1100)).await;
        let files = vec![FileSource::Path(file.clone())];
        a.send_files(to, files).await.unwrap();
        assert_eq!(names(), order);
    }
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn remove_destination_removes_the_pair() {
    let (a, _b, relay) = paired_cores().await;
    let id = a.destinations()[0].id.clone();
    a.remove_destination(&format!("{id}/{}", "00".repeat(16)))
        .await
        .unwrap();
    assert!(a.destinations().is_empty());
    assert!(state_of(&relay, "a").devices.is_empty());
    assert!(a.remove_destination(&id).await.is_err());
}

#[tokio::test]
async fn a_65th_folder_is_refused() {
    let tmp = tempfile::TempDir::new().unwrap();
    let core = Core::open(options(&tmp.path().join("home")).0).unwrap();
    for n in 0..64 {
        let label = n.to_string();
        core.add_folder(tmp.path().to_owned(), &label)
            .await
            .unwrap();
    }
    assert!(
        core.add_folder(tmp.path().to_owned(), "more")
            .await
            .is_err()
    );
    assert_eq!(core.folders().len(), 64);
}

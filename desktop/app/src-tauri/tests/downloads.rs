//! Where what arrives goes when the system knows no Downloads folder, or knows one that is not there.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use common::{device_at, paired_apps};
use homeflight_lib::state::{AppState, downloads};
use tempfile::TempDir;

fn unknown() -> tauri::Result<PathBuf> {
    Err(tauri::Error::UnknownPath)
}

#[test]
fn a_system_with_no_downloads_folder_uses_the_one_of_the_home() {
    let home = PathBuf::from("/home/me");
    let known = PathBuf::from("/data/Descargas");
    assert_eq!(downloads(Ok(known.clone()), unknown()).unwrap(), known);
    assert_eq!(
        downloads(unknown(), Ok(home.clone())).unwrap(),
        home.join("Downloads")
    );
    assert!(downloads(unknown(), unknown()).is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_is_made_only_when_something_arrives() {
    let (a, b, homes) = paired_apps().await;
    let inbox = homes.path().join("b-inbox");
    assert!(!inbox.exists());
    let file = homes.path().join("note.txt");
    fs::write(&file, b"abc").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    let end = Instant::now() + Duration::from_mins(1);
    while b.received_dir(&id).is_err() {
        assert!(Instant::now() < end, "it arrives");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(fs::read(inbox.join("note.txt")).unwrap(), b"abc");
}

/// A folder that cannot be made, as on a drive that is not there.
#[tokio::test(flavor = "multi_thread")]
async fn the_app_starts_with_a_folder_that_cannot_be_made() {
    let homes = TempDir::new().unwrap();
    fs::write(homes.path().join("a-inbox"), b"no folder").unwrap();
    let app: Arc<AppState> = Arc::new(device_at(&homes, "a"));
    let core = app.core().unwrap();
    core.start().await;
    app.settle().await;
    assert!(app.settings().is_ok());
    core.stop().await;
}

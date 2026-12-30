//! A folder the system does not let the app use: on macOS the user may refuse Downloads or any other.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::{Duration, Instant};

use common::{device_at, paired_apps};
use homeflight_lib::commands::inspect_paths;
use tempfile::TempDir;

fn allow(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn what_comes_to_a_refused_folder_is_not_told_as_saved_on_either_side() {
    let (a, b, homes) = paired_apps().await;
    let standard = b.inbox().standard;
    fs::create_dir_all(&standard).unwrap();
    allow(&standard, 0o000);
    let file = homes.path().join("one.txt");
    fs::write(&file, b"one").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        assert_ne!(a.transfers().unwrap()[0]["state"]["kind"], "delivered");
        assert!(b.transfers().unwrap().is_empty());
        assert!(b.received_dir(&id).is_err());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    // Its sender still has it, and says so.
    assert_eq!(a.transfers().unwrap()[0]["state"]["kind"], "waiting");
    assert!(b.look_refused().await && b.is_refused());
    allow(&standard, 0o700);
    assert!(!b.look_refused().await && !a.look_refused().await);
    assert!(fs::read_dir(&standard).unwrap().next().is_none());
}

/// It can be read and nothing can be written there: the sender keeps it, and it arrives once it can.
#[tokio::test(flavor = "multi_thread")]
async fn what_comes_to_a_folder_without_writing_waits_until_there_is() {
    let (a, b, homes) = paired_apps().await;
    let standard = b.inbox().standard;
    fs::create_dir_all(&standard).unwrap();
    assert!(!b.look_refused().await);
    allow(&standard, 0o500);
    let touched = fs::metadata(&standard).unwrap().modified().unwrap();
    let file = homes.path().join("one.txt");
    fs::write(&file, b"one").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    a.send_files(&to, vec![file]).await.unwrap();
    let kind = || a.transfers().unwrap()[0]["state"]["kind"].clone();
    let began = Instant::now();
    while began.elapsed() < Duration::from_secs(5) {
        assert!(kind() != "declined" && kind() != "delivered", "{}", kind());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(b.look_refused().await && b.news_of_refusal());
    allow(&standard, 0o700);
    assert!(!b.look_refused().await);
    assert_eq!(
        fs::metadata(&standard).unwrap().modified().unwrap(),
        touched
    );
    while kind() != "delivered" {
        assert!(began.elapsed() < Duration::from_secs(90), "{}", kind());
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(fs::read(standard.join("one.txt")).unwrap(), b"one");
}

/// macOS looks only once something has come, so that the system does not ask the user before: one comes.
#[cfg(target_os = "macos")]
async fn something_has_come() {
    let (a, b, homes) = paired_apps().await;
    let file = homes.path().join("first.txt");
    fs::write(&file, b"first").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    let began = Instant::now();
    while b.received_dir(&id).is_err() {
        assert!(began.elapsed() < Duration::from_mins(1), "nothing came");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    a.close().await;
    b.close().await;
}

/// A start says it at once, and it is told with a notice only the first time.
#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_is_told_once_and_remembered_until_it_is_over() {
    #[cfg(target_os = "macos")]
    something_has_come().await;
    let homes = TempDir::new().unwrap();
    let app = device_at(&homes, "a");
    let standard = app.inbox().standard;
    fs::create_dir_all(&standard).unwrap();
    assert!(!app.look_refused().await && !app.news_of_refusal());
    allow(&standard, 0o000);
    assert!(app.look_refused().await);
    assert!(app.news_of_refusal() && !app.news_of_refusal());
    app.close().await;
    drop(app);

    let app = device_at(&homes, "a");
    assert!(app.is_refused(), "before any look");
    assert!(app.look_refused().await && !app.news_of_refusal());
    allow(&standard, 0o700);
    assert!(!app.look_refused().await && !app.news_of_refusal());
    app.close().await;
    drop(app);

    let app = device_at(&homes, "a");
    assert!(!app.is_refused());
    allow(&standard, 0o000);
    assert!(app.look_refused().await && app.news_of_refusal(), "again");
    allow(&standard, 0o700);
}

/// It is shown as one that is gone: Settings say the usual folder, and what arrives goes there.
#[tokio::test(flavor = "multi_thread")]
async fn a_chosen_folder_that_is_refused_later_gives_way_to_the_usual_one() {
    let homes = TempDir::new().unwrap();
    let photos = homes.path().join("photos");
    fs::create_dir(&photos).unwrap();
    let app = device_at(&homes, "a");
    let standard = app.inbox().standard;
    app.choose_inbox(Some(photos.clone())).await.unwrap();
    assert_eq!(app.inbox().used, photos);

    allow(&photos, 0o000);
    assert!(app.settle().await);
    assert_eq!(app.inbox().used, standard);
    assert_eq!(app.inbox().view().path, standard.display().to_string());
    app.close().await;
    drop(app);
    let app = device_at(&homes, "a");
    assert_eq!(app.inbox().used, standard, "also after a start");

    allow(&photos, 0o700);
    assert!(app.settle().await);
    assert_eq!(app.inbox().used, photos);
}

#[tokio::test]
async fn a_file_that_may_not_be_opened_is_not_readable() {
    let home = TempDir::new().unwrap();
    let file = home.path().join("a");
    fs::write(&file, b"abc").unwrap();
    let path = file.to_str().unwrap().to_owned();
    assert!(inspect_paths(vec![path.clone()]).await[0].readable);
    allow(&file, 0o000);
    assert!(!inspect_paths(vec![path]).await[0].readable);
}

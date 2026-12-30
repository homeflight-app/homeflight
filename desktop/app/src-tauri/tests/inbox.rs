//! Where what arrives is saved, and the change of folder with the engine open.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::{Pair, device_at, join_code, paired_apps, paired_by};
use homeflight_lib::commands::pairing::{By, PairStart};
use homeflight_lib::disk::arriving;
use homeflight_lib::inbox::{Inbox, beneath};
use homeflight_lib::state::AppState;
use homeflight_lib::texts::keep;
use tempfile::TempDir;

/// How long the large sends may take. macOS flushes the whole drive at each save, seconds apiece on a slow
/// disk, and several sends run at once.
const LIMIT: Duration = Duration::from_mins(if cfg!(target_os = "macos") { 10 } else { 1 });

/// Waits until `done` gives something.
async fn until<T>(mut done: impl FnMut() -> Option<T>) -> T {
    let found = async {
        loop {
            if let Some(found) = done() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let found = tokio::time::timeout(LIMIT, found).await;
    found.expect("in time")
}

/// Sends a file called `name` from `a`, and gives its id and where `b` says it is.
async fn sent(a: &AppState, b: &AppState, homes: &TempDir, name: &str) -> (String, PathBuf) {
    let file = homes.path().join(name);
    fs::write(&file, name).unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    let dir = until(|| b.received_dir(&id).ok()).await;
    (id, dir)
}

fn dir(homes: &TempDir, name: &str) -> PathBuf {
    let dir = homes.path().join(name);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Makes what is half received in `inbox` three minutes older.
fn age(inbox: &Path) {
    let then = SystemTime::now() - Duration::from_mins(3);
    for file in fs::read_dir(inbox.join(".homeflight-partial")).unwrap() {
        let file = fs::File::options().write(true).open(file.unwrap().path());
        file.unwrap().set_modified(then).unwrap();
    }
}

/// Leaves in `inbox` what the engine leaves of something half received.
fn half(inbox: &Path) -> PathBuf {
    let partial = inbox.join(".homeflight-partial");
    fs::create_dir_all(&partial).unwrap();
    let head = partial.join("00112233445566778899aabbccddeeff.head");
    fs::write(&head, b"head").unwrap();
    head
}

#[tokio::test(flavor = "multi_thread")]
async fn what_arrives_goes_to_the_chosen_folder_and_the_old_still_opens() {
    let (a, b, homes) = paired_apps().await;
    let standard = b.inbox().standard;
    let (old, at) = sent(&a, &b, &homes, "one.txt").await;
    assert_eq!(at, standard);

    let photos = dir(&homes, "photos");
    let view = b.choose_inbox(Some(photos.clone())).await.unwrap();
    assert_eq!(view.path, photos.display().to_string());
    let (new, at) = sent(&a, &b, &homes, "two.txt").await;
    assert_eq!(at, photos);
    assert_eq!(fs::read(photos.join("two.txt")).unwrap(), b"two.txt");
    assert_eq!(b.received_dir(&old).unwrap(), standard);

    // The other way too: what waits to be sent and the pairing go through the change.
    let (_, at) = sent(&b, &a, &homes, "three.txt").await;
    assert_eq!(at, a.inbox().standard);
    b.choose_inbox(None).await.unwrap();
    let (_, at) = sent(&a, &b, &homes, "four.txt").await;
    assert_eq!(at, standard);
    assert_eq!(b.received_dir(&new).unwrap(), photos);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_large_send_that_is_arriving_is_finished_where_it_began() {
    let (a, b, homes) = paired_apps().await;
    let standard = b.inbox().standard;
    let file = homes.path().join("film.bin");
    fs::write(&file, vec![7; 34 << 20]).unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    until(|| arriving(&standard).then_some(())).await;

    let photos = dir(&homes, "photos");
    let view = b.choose_inbox(Some(photos.clone())).await.unwrap();
    // The row says the chosen one at once.
    assert_eq!(view.path, photos.display().to_string());
    assert_eq!(b.inbox().used, standard);
    assert!(b.inbox().waits());
    let at = until(|| b.received_dir(&id).ok()).await;
    assert_eq!(at, standard);
    assert_eq!(fs::metadata(at.join("film.bin")).unwrap().len(), 34 << 20);
    while !b.settle().await {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(b.inbox().used, photos);
    let (_, at) = sent(&a, &b, &homes, "after.txt").await;
    assert_eq!(at, photos);
}

/// Lets time pass until the change goes ahead: `some` says that part of the send is still there.
async fn stopped(b: &AppState, standard: &Path, some: &impl Fn() -> bool) {
    // What was on its way may still be written, and holds it again.
    while b.inbox().waits() {
        assert!(some(), "it was cut in the middle");
        age(standard);
        b.settle().await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// One stops in the middle of a send from `a` to `b`; the folder changes; both are back.
async fn cut(b_first: bool) {
    let (a, b, homes) = paired_apps().await;
    let standard = b.inbox().standard;
    let bytes: Vec<u8> = (0..50_u32 << 18).flat_map(u32::to_le_bytes).collect();
    let file = homes.path().join("film.bin");
    fs::write(&file, &bytes).unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    let count = standard.join(format!(".homeflight-partial/{id}.next"));
    let some = || fs::read_to_string(&count).is_ok_and(|n| n != "0");
    until(|| some().then_some(())).await;
    let first = if b_first { &b } else { &a };
    first.core().unwrap().stop().await;
    let photos = dir(&homes, "photos");
    b.choose_inbox(Some(photos.clone())).await.unwrap();
    assert_eq!(b.inbox().used, standard, "a piece came a moment ago");
    stopped(&b, &standard, &some).await;
    assert_eq!(b.inbox().used, photos);
    assert!(!standard.join(".homeflight-partial").exists());
    // Its sender begins again by itself when it hears the other one back.
    if !b_first {
        a.core().unwrap().start().await;
    }
    let at = until(|| b.received_dir(&id).ok()).await;
    assert_eq!(at, photos);
    assert!(fs::read(photos.join("film.bin")).unwrap() == bytes);
    assert!(!standard.join("film.bin").exists());
    assert!(!photos.join(".homeflight-partial").exists());
    until(|| (a.transfers().unwrap()[0]["state"]["kind"] == "delivered").then_some(())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_whose_sender_left_halfway_comes_whole_to_the_new_folder() {
    Box::pin(cut(false)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_whose_receiver_left_halfway_comes_whole_to_the_new_folder() {
    Box::pin(cut(true)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pairing_on_the_screen_holds_the_change() {
    let own = || PairStart::InviteOwnCode;
    let Pair {
        a,
        homes,
        mut a_events,
        ..
    } = paired_by(own()).await;
    let photos = dir(&homes, "photos");
    let id = a.pair_start(own()).await.unwrap();
    let code = join_code(&mut a_events).await;
    a.choose_inbox(Some(photos.clone())).await.unwrap();
    assert!(a.inbox().waits(), "its code is shown");
    assert!(!a.settle().await);
    assert!(!code.is_empty());
    a.pair_cancel(&id).unwrap();
    assert!(a.settle().await);

    // An invitation by link that nobody opened does not: it outlives the change.
    let link = PairStart::InvitePerson {
        by: By::Link,
        folder: None,
        name_hint: "Ana".to_owned(),
    };
    let id = a.pair_start(link).await.unwrap();
    let listed = || serde_json::to_value(a.invitations().unwrap()).unwrap();
    until(|| (listed()[0]["id"] == id.as_str()).then_some(())).await;
    a.choose_inbox(None).await.unwrap();
    assert!(!a.inbox().waits());
    assert_eq!(listed()[0]["id"], id.as_str());
}

#[test]
fn the_root_of_a_drive_gets_a_folder_of_ours() {
    let root = std::env::temp_dir().ancestors().last().unwrap().to_owned();
    assert_eq!(beneath(root.clone(), true), root.join("Homeflight"));
    assert_eq!(beneath(root.clone(), false), root);
    let deep = root.join("deep");
    assert_eq!(beneath(deep.clone(), true), deep);
}

#[cfg(unix)]
#[test]
fn a_whole_disk_of_macos_gets_a_folder_of_ours() {
    let disk = PathBuf::from("/Volumes/Photos");
    let own = disk.join("Homeflight");
    assert_eq!(beneath(disk.clone(), true), own);
    assert_eq!(beneath(own.clone(), true), own);
    assert_eq!(beneath(disk.join("2026"), true), disk.join("2026"));
    assert_eq!(beneath(disk.clone(), false), disk);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_waits_goes_on_after_the_change_and_a_command_holds_it() {
    let (a, b, homes) = paired_apps().await;
    b.core().unwrap().stop().await;
    let file = homes.path().join("late.txt");
    fs::write(&file, b"late").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    until(|| {
        let state = a.transfers().unwrap()[0]["state"]["kind"].clone();
        (state == "waiting").then_some(())
    })
    .await;

    let held = a.held().await.unwrap();
    let photos = dir(&homes, "photos");
    a.choose_inbox(Some(photos.clone())).await.unwrap();
    assert!(a.inbox().waits());
    drop(held);
    assert!(a.settle().await);
    assert_eq!(a.inbox().used, photos);
    b.core().unwrap().start().await;
    until(|| b.received_dir(&id).ok()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_is_not_there_gives_way_to_the_usual_one_until_it_is_back() {
    let homes = TempDir::new().unwrap();
    let disk = dir(&homes, "disk");
    let app = device_at(&homes, "a");
    let standard = app.inbox().standard;
    app.choose_inbox(Some(disk.clone())).await.unwrap();
    app.close().await;
    drop(app);
    let app = device_at(&homes, "a");
    assert_eq!(app.inbox().used, disk);
    app.close().await;
    drop(app);

    fs::remove_dir(&disk).unwrap();
    let app = device_at(&homes, "a");
    let inbox = app.inbox();
    assert_eq!(
        (inbox.used, inbox.chosen),
        (standard.clone(), Some(disk.clone()))
    );
    assert!(!app.settle().await);
    // Back while the app runs; and gone again.
    fs::create_dir(&disk).unwrap();
    assert!(app.settle().await);
    assert_eq!(app.inbox().used, disk);
    fs::remove_dir(&disk).unwrap();
    assert!(app.settle().await);
    assert_eq!(app.inbox().used, standard);
    app.close().await;
    fs::create_dir(&disk).unwrap();
    assert!(!app.settle().await, "a closed app opens nothing");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_waits_for_what_was_arriving_and_clears_what_stopped() {
    let homes = TempDir::new().unwrap();
    let app = device_at(&homes, "a");
    let standard = app.inbox().standard;
    let head = half(&standard);
    let photos = dir(&homes, "photos");
    app.choose_inbox(Some(photos.clone())).await.unwrap();
    app.close().await;
    drop(app);
    let app = device_at(&homes, "a");
    assert_eq!(app.inbox().used, standard);
    assert!(!app.settle().await);
    app.close().await;
    drop(app);
    // Not the engine's: it stays.
    let other = head.with_file_name("notes.head");
    fs::write(&other, b"mine").unwrap();
    age(&standard);
    let app = device_at(&homes, "a");
    assert_eq!(app.inbox().used, photos);
    assert!(!head.exists() && other.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_that_cannot_be_is_refused_and_nothing_changes() {
    let homes = TempDir::new().unwrap();
    let app = device_at(&homes, "a");
    let taken = dir(&homes, "taken");
    app.add_folder(taken.clone(), "Taken").await.unwrap();
    let file = homes.path().join("file");
    fs::write(&file, b"").unwrap();
    let own = homes.path().join("a");
    let mut wrong = vec![taken, file, own.clone(), dir(&homes, "a/deep")];
    wrong.extend([homes.path().join("none"), PathBuf::from("photos")]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let closed = dir(&homes, "closed");
        fs::set_permissions(&closed, fs::Permissions::from_mode(0o500)).unwrap();
        let link = homes.path().join("link");
        symlink(&own, &link).unwrap();
        wrong.extend([closed, link, PathBuf::from("/")]);
    }
    let before = app.inbox();
    for dir in wrong {
        let error = app.choose_inbox(Some(dir.clone())).await.unwrap_err();
        assert_eq!(error.code, "inbox", "{}", dir.display());
    }
    assert_eq!(app.inbox(), before);
}

/// The page's `rows.test.ts` has the same.
#[test]
fn a_place_is_the_name_of_its_folder() {
    keep(TempDir::new().unwrap().path(), "en", true);
    let standard = PathBuf::from("/home/me/Downloads/Homeflight");
    let mut inbox = Inbox {
        used: standard.clone(),
        chosen: None,
        mount: None,
        there: false,
        standard,
    };
    let at = |inbox: &Inbox, path: &str| inbox.place(Some(Path::new(path)));
    assert_eq!(inbox.place(None), "Downloads › Homeflight");
    inbox.used = PathBuf::from("/media/disk/Photos");
    assert_eq!(inbox.place(None), "Photos");
    assert_eq!(at(&inbox, "/media/disk/Photos"), "Photos");
    assert_eq!(at(&inbox, "/media/disk/Photos/Ana"), "Ana");
    let usual = "/home/me/Downloads/Homeflight";
    assert_eq!(at(&inbox, usual), "Downloads › Homeflight");
    let person = format!("{usual}/Ana");
    assert_eq!(at(&inbox, &person), "Downloads › Homeflight › Ana");
    assert_eq!(at(&inbox, "/home/me/Before"), "Before");
}

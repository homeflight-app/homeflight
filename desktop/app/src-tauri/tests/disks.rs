//! A chosen folder whose disk hangs, goes or is shared, and an engine that does not open. The disk
//! that hangs is a real one: a FUSE mount nobody answers for (`fusermount3`, of the package fuse3).
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::io::IoSliceMut;
use std::mem::MaybeUninit;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::fs::symlink;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use common::{Pair, device_at, paired_apps, paired_by};
use homeflight_lib::commands::pairing::{By, PairStart};
use homeflight_lib::disk::{ANSWER, ask, clear};
use homeflight_lib::end::end;
use homeflight_lib::state::AppState;
use rustix::io::{FdFlags, fcntl_setfd};
use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
use tempfile::TempDir;

/// A disk over `dir` that answers nothing until this is dropped.
struct Hung(PathBuf, Option<OwnedFd>);

impl Hung {
    fn over(dir: &Path) -> Self {
        let (ours, theirs) = UnixStream::pair().unwrap();
        // For the program to have it.
        fcntl_setfd(&theirs, FdFlags::empty()).unwrap();
        let mut mount = Command::new("fusermount3");
        mount.args(["-o", "fsname=hung", "--"]).arg(dir);
        mount.env("_FUSE_COMMFD", theirs.as_raw_fd().to_string());
        assert!(mount.status().expect("fusermount3").success());
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let mut byte = [0];
        let mut into = [IoSliceMut::new(&mut byte)];
        recvmsg(&ours, &mut into, &mut control, RecvFlags::empty()).unwrap();
        let disk = control.drain().find_map(|message| match message {
            RecvAncillaryMessage::ScmRights(mut fds) => fds.next(),
            _ => None,
        });
        Hung(dir.to_owned(), Some(disk.expect("the disk")))
    }
}

impl Drop for Hung {
    fn drop(&mut self) {
        let mut unmount = Command::new("fusermount3");
        let _ = unmount.args(["-u", "-z", "--"]).arg(&self.0).status();
        // Whoever waits for it hears that it is gone.
        self.1.take();
    }
}

fn dir(homes: &TempDir, name: &str) -> PathBuf {
    let dir = homes.path().join(name);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Leaves in `inbox` what the engine leaves of something that stopped halfway.
fn half(inbox: &Path) -> PathBuf {
    let partial = inbox.join(".homeflight-partial");
    fs::create_dir_all(&partial).unwrap();
    let head = partial.join("00112233445566778899aabbccddeeff.head");
    fs::write(&head, b"head").unwrap();
    let then = SystemTime::now() - Duration::from_mins(3);
    let file = fs::File::options().write(true).open(&head).unwrap();
    file.set_modified(then).unwrap();
    head
}

/// Asserts that who asks something of `app` is answered at once.
async fn answers(app: &AppState) {
    let asked = Instant::now();
    let _ = app.inbox().view();
    app.held().await.unwrap();
    assert!(asked.elapsed() < Duration::from_millis(500), "it waited");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_hangs_is_one_that_is_not_there() {
    let Pair { b: app, homes, .. } = paired_by(PairStart::InviteOwnCode).await;
    let (disk, other) = (dir(&homes, "disk"), dir(&homes, "other"));
    let standard = app.inbox().standard;
    app.choose_inbox(Some(disk.clone())).await.unwrap();
    // The engine is connected, and has nothing to do in the folder.
    tokio::time::sleep(Duration::from_secs(2)).await;

    let hung = Hung::over(&disk);
    let began = Instant::now();
    let asking = async {
        tokio::time::sleep(Duration::from_secs(1)).await;
        answers(&app).await;
    };
    let (settled, ()) = tokio::join!(app.settle(), asking);
    assert!(settled && began.elapsed() < Duration::from_secs(8));
    assert_eq!(app.inbox().used, standard);
    assert_eq!(app.inbox().view().path, standard.display().to_string());
    // It cannot be chosen, and it can be left for another.
    let error = app.choose_inbox(Some(disk.clone())).await.unwrap_err();
    assert_eq!(error.code, "inbox");
    drop(hung);
    // Who was waiting for it hears a moment later that it is back.
    while !app.settle().await {
        assert!(
            began.elapsed() < Duration::from_secs(30),
            "it answers again"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(app.inbox().used, disk);
    tokio::time::sleep(Duration::from_secs(2)).await;
    let hung = Hung::over(&disk);
    app.choose_inbox(Some(other.clone())).await.unwrap();
    assert_eq!(app.inbox().used, other);
    drop(hung);

    while app.choose_inbox(Some(disk.clone())).await.is_err() {
        assert!(began.elapsed() < Duration::from_mins(2));
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    app.close().await;
    drop(app);
    // The start does not wait for it either.
    let hung = Hung::over(&disk);
    let began = Instant::now();
    let app = device_at(&homes, "b");
    assert!(began.elapsed() < Duration::from_secs(5));
    assert_eq!(app.inbox().used, standard);
    drop(hung);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_engine_that_hangs_with_its_disk_holds_nobody() {
    let homes = TempDir::new().unwrap();
    let disk = dir(&homes, "disk");
    let app = device_at(&homes, "a");
    let standard = app.inbox().standard;
    app.choose_inbox(Some(disk.clone())).await.unwrap();
    let hung = Hung::over(&disk);
    // Without a relay it looks in the folder again and again.
    app.core().unwrap().start().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!app.settle().await, "it does not stop");
    assert_eq!(app.inbox().view().path, standard.display().to_string());
    let (settled, ()) = tokio::join!(app.settle(), answers(&app));
    assert!(!settled);
    let began = Instant::now();
    let mut ended = None;
    end(app.close(), || ended = Some(began.elapsed()), || {}).await;
    assert!(ended.unwrap() < Duration::from_secs(3));
    drop(hung);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_engine_that_hung_goes_on_when_its_disk_answers() {
    let (a, b, homes) = paired_apps().await;
    let disk = dir(&homes, "disk");
    b.choose_inbox(Some(disk.clone())).await.unwrap();
    b.core().unwrap().stop().await;
    let hung = Hung::over(&disk);
    b.core().unwrap().start().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!b.settle().await, "it does not stop");
    drop(hung);
    let began = Instant::now();
    let settled = async |done: &dyn Fn() -> bool| {
        while !done() {
            assert!(
                began.elapsed() < Duration::from_secs(30),
                "it answers again"
            );
            b.settle().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    // A command keeps the engine, stopped, from its start: it is tried again soon.
    let busy = b.held().await.unwrap();
    settled(&|| b.inbox().there).await;
    assert!(!b.settle().await);
    assert!(b.unsettled());
    drop(busy);
    settled(&|| !b.unsettled()).await;
    let file = homes.path().join("late.txt");
    fs::write(&file, b"late").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    while b.received_dir(&id).is_err() {
        assert!(began.elapsed() < Duration::from_mins(1), "it did not come");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(fs::read(disk.join("late.txt")).unwrap(), b"late");
}

#[test]
fn nothing_more_is_asked_of_a_disk_until_it_answers() {
    let dir = Path::new("/a disk of this test");
    let (answer, wait) = mpsc::channel::<()>();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&asked);
    let began = Instant::now();
    let first = ask(dir, move || {
        count.fetch_add(1, Ordering::SeqCst);
        wait.recv().unwrap();
    });
    assert_eq!(first, None);
    assert!(began.elapsed() < ANSWER * 2);
    for _ in 0..5 {
        let count = Arc::clone(&asked);
        assert_eq!(ask(dir, move || count.fetch_add(1, Ordering::SeqCst)), None);
    }
    assert!(began.elapsed() < ANSWER * 2, "it is waited for once");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(ask(Path::new("/another"), || 7), Some(7));
    answer.send(()).unwrap();
    while ask(dir, || 7).is_none() {
        assert!(began.elapsed() < ANSWER * 3);
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn the_app_ends_in_three_seconds_whatever_happens() {
    let runtime = || {
        let mut one = tokio::runtime::Builder::new_current_thread();
        one.enable_time().build().unwrap()
    };
    let limit = Duration::from_millis(3200);
    // An engine that does not stop.
    let (began, mut ended) = (Instant::now(), None);
    let exit = || ended = Some(began.elapsed());
    runtime().block_on(end(std::future::pending(), exit, || {}));
    assert!(ended.unwrap() < limit);
    // One that holds the thread of everybody else.
    let (kill, killed) = mpsc::channel();
    let began = Instant::now();
    let stuck = async { std::thread::sleep(Duration::from_secs(5)) };
    let kill = move || kill.send(began.elapsed()).unwrap();
    runtime().block_on(end(stuck, || {}, kill));
    assert!(killed.try_recv().unwrap() < limit);
}

/// A link to another disk, or an empty directory in its place, is a mount point with and without
/// its disk.
#[tokio::test(flavor = "multi_thread")]
async fn an_empty_mount_point_is_not_the_folder() {
    let homes = TempDir::new().unwrap();
    let elsewhere = TempDir::new_in("/dev/shm").unwrap();
    let (point, photos) = (homes.path().join("disk"), homes.path().join("disk/photos"));
    fs::create_dir(elsewhere.path().join("photos")).unwrap();
    let mount = || symlink(elsewhere.path(), &point).unwrap();
    mount();
    let app = device_at(&homes, "a");
    let standard = app.inbox().standard;
    app.choose_inbox(Some(photos.clone())).await.unwrap();
    assert_eq!(app.inbox().mount, Some(point.clone()));
    assert!(!app.settle().await, "it is there");

    fs::remove_file(&point).unwrap();
    fs::create_dir_all(&photos).unwrap();
    assert!(app.settle().await);
    assert_eq!(app.inbox().used, standard);
    app.close().await;
    drop(app);
    let app = device_at(&homes, "a");
    assert_eq!(app.inbox().used, standard, "also after a start");

    fs::remove_dir_all(&point).unwrap();
    mount();
    assert!(app.settle().await);
    assert_eq!(app.inbox().used, photos);
}

/// A network folder that connects again answers nothing for a moment.
#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_is_away_for_a_moment_is_still_there() {
    let homes = TempDir::new().unwrap();
    let elsewhere = TempDir::new_in("/dev/shm").unwrap();
    let point = homes.path().join("disk");
    symlink(elsewhere.path(), &point).unwrap();
    let app = device_at(&homes, "a");
    app.choose_inbox(Some(point.clone())).await.unwrap();
    fs::remove_file(&point).unwrap();
    let back = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        symlink(elsewhere.path(), &point).unwrap();
    };
    let (settled, ()) = tokio::join!(app.settle(), back);
    assert!(!settled && app.inbox().there);
    assert_eq!(app.inbox().used, point);
}

/// The app sees it at once, and what is arriving in the empty folder does not hold it there.
#[tokio::test(flavor = "multi_thread")]
async fn a_disk_that_goes_is_left_before_much_lands_in_its_empty_place() {
    let (a, b, homes) = paired_apps().await;
    let elsewhere = TempDir::new_in("/dev/shm").unwrap();
    let (point, photos) = (homes.path().join("disk"), homes.path().join("disk/photos"));
    fs::create_dir(elsewhere.path().join("photos")).unwrap();
    symlink(elsewhere.path(), &point).unwrap();
    let standard = b.inbox().standard;
    b.choose_inbox(Some(photos.clone())).await.unwrap();
    let follow = async {
        loop {
            b.settle().await;
            b.rest().await;
        }
    };
    let goes = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!(b.inbox().used, photos);
        fs::remove_file(&point).unwrap();
        let began = Instant::now();
        // A piece that came a moment ago.
        let head = half(&photos);
        let file = fs::File::options().write(true).open(head).unwrap();
        file.set_modified(SystemTime::now()).unwrap();
        while b.inbox().used != standard {
            assert!(began.elapsed() < Duration::from_secs(8), "still there");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let file = homes.path().join("late.txt");
        fs::write(&file, b"late").unwrap();
        let to = a.destinations().unwrap().remove(0).id;
        a.send_files(&to, vec![file]).await.unwrap();
        while !standard.join("late.txt").exists() {
            assert!(began.elapsed() < Duration::from_mins(1), "it did not come");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::select! {
        () = follow => {}
        () = goes => {}
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn only_what_was_for_this_device_is_cleared() {
    let ana = PairStart::InvitePerson {
        by: By::Code,
        folder: None,
        name_hint: "Ana".to_owned(),
    };
    let Pair { b, homes, .. } = paired_by(ana).await;
    let standard = b.inbox().standard;
    let person = b.destinations().unwrap().remove(0).name;
    b.core().unwrap().stop().await;
    let (own, theirs) = (half(&standard), half(&standard.join(person)));
    // Of another computer that saves in the same folder.
    let foreign = half(&standard.join("Somebody else"));
    let photos = dir(&homes, "photos");
    b.choose_inbox(Some(photos.clone())).await.unwrap();
    assert_eq!(b.inbox().used, photos);
    assert!(!own.exists() && !theirs.exists());
    assert!(foreign.exists());
}

#[test]
fn a_new_folder_inside_the_old_one_keeps_what_it_has() {
    let homes = TempDir::new().unwrap();
    let (old, new) = (dir(&homes, "old"), dir(&homes, "old/Homeflight"));
    let (outer, inner) = (half(&old), half(&new));
    clear(&old, &new, &["Homeflight".to_owned()]);
    assert!(outer.exists() && inner.exists());
    clear(&old, &dir(&homes, "new"), &["Homeflight".to_owned()]);
    assert!(!outer.exists() && !inner.exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_does_not_wait_for_ever_for_an_engine_that_does_not_open() {
    let homes = TempDir::new().unwrap();
    let photos = dir(&homes, "photos");
    let app = Arc::new(device_at(&homes, "a"));
    let (key, aside) = (homes.path().join("a/master.key"), homes.path().join("key"));
    fs::rename(&key, &aside).unwrap();
    // The key is a directory: it cannot be read nor made again.
    fs::create_dir(&key).unwrap();
    let changing = Arc::clone(&app);
    let to = photos.clone();
    let change = tokio::spawn(async move { changing.choose_inbox(Some(to)).await });
    tokio::time::sleep(Duration::from_secs(2)).await;
    let asked = tokio::time::timeout(Duration::from_secs(7), app.set_name("new")).await;
    assert_eq!(asked.expect("an answer").unwrap_err().code, "closed");

    fs::remove_dir(&key).unwrap();
    fs::rename(&aside, &key).unwrap();
    change.await.unwrap().unwrap();
    app.set_name("new").await.unwrap();
    assert_eq!(app.inbox().used, photos);
}

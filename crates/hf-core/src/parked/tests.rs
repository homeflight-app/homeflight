use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use hf_crypto::keys::Signer;
use hf_proto::common::Id16;

use crate::control::Reply;
use crate::partial::PARTIAL_DIR;
use crate::partial::fixture::{Fixture, object, unix_now};
use crate::replies::{Finished, Received};
use crate::transfers::{ASK_EVERY, Outcome, PROGRESS_TIMEOUT, Transfers};

mod again;

fn park_complete(
    f: &Fixture,
    tid: Id16,
    head: &[u8],
    done: u64,
    contents: &[&[u8]],
) -> Vec<PathBuf> {
    super::create(&f.dir, &tid, head).unwrap();
    super::write_next(&f.dir, &tid, done).unwrap();
    contents
        .iter()
        .enumerate()
        .map(|(index, bytes)| {
            let path = f
                .dir
                .join(PARTIAL_DIR)
                .join(format!("{}-{index}.partial", hex::encode(tid)));
            std::fs::write(&path, bytes).unwrap();
            path
        })
        .collect()
}

fn file_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .filter(|entry| entry.file_type().unwrap().is_file())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn assert_one_ack(t: &mut Transfers<'_>, tid: Id16) {
    let answers = t.take_answers();
    assert_eq!(answers.len(), 1);
    assert!(matches!(&answers[0].reply, Reply::Ack { transfer, .. } if *transfer == tid));
}

fn assert_recorded(home: &Path, tid: &Id16) {
    assert!(Received::open(home, unix_now()).unwrap().get(tid).is_some());
}

#[test]
fn expire_pauses_only_the_transfer_without_progress() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let big = vec![1u8; 17 * 1024 * 1024];
    let (tid_a, head_a, chunks_a) = f.sealed("a.bin", b"test data");
    let (tid_b, head_b, chunks_b) = f.sealed("b.bin", &big);
    let t0 = Instant::now();
    let at = |secs| t0 + Duration::from_secs(secs);
    let mut t = Transfers::default();
    t.serve(&object(tid_a, 0, &head_a), &ctx, at(60)).unwrap();
    t.serve(&object(tid_b, 0, &head_b), &ctx, t0).unwrap();
    let (n, bytes) = &chunks_b[0];
    t.serve(&object(tid_b, *n, bytes), &ctx, at(10)).unwrap();
    let staging = f.dir.join(PARTIAL_DIR);
    let partial_b = staging.join(format!("{}-0.partial", hex::encode(tid_b)));
    assert!(partial_b.exists());
    let now = at(10) + PROGRESS_TIMEOUT;
    assert_eq!(t.expire(now), 1);
    assert!(partial_b.exists(), "the paused transfer lost its partial");
    assert!(
        staging
            .join(format!("{}.next", hex::encode(tid_b)))
            .exists()
    );
    let (n, bytes) = &chunks_a[0];
    let done = t.serve(&object(tid_a, *n, bytes), &ctx, now).unwrap();
    assert!(matches!(done, Outcome::Done(names, _) if names == ["a.bin"]));
    assert_eq!(std::fs::read(f.dir.join("a.bin")).unwrap(), b"test data");
}

#[test]
fn rejected_chunk_does_not_extend_the_limit() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("refused.bin", b"test data");
    let t0 = Instant::now();
    let at = |secs| t0 + Duration::from_secs(secs);
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, t0).unwrap();
    let (n, bytes) = &chunks[0];
    let mut bad = bytes.clone();
    bad[0] ^= 0xff;
    let outcome = t.serve(&object(tid, *n, &bad), &ctx, at(100)).unwrap();
    assert!(matches!(outcome, Outcome::Idle));
    assert_eq!(t.expire(at(125)), 1);
    assert_eq!(t.next_deadline(), None);
}

#[test]
fn two_equal_names_in_one_manifest_both_arrive() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed_many(&[("photo.txt", 3), ("photo.txt", 3)], b"onetwo");
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let mut outcome = None;
    for (n, bytes) in &chunks {
        outcome = Some(t.serve(&object(tid, *n, bytes), &ctx, now).unwrap());
    }
    assert!(
        matches!(outcome, Some(Outcome::Done(names, 6)) if names == ["photo.txt", "photo (2).txt"])
    );
    assert_eq!(std::fs::read(f.dir.join("photo.txt")).unwrap(), b"one");
    assert_eq!(std::fs::read(f.dir.join("photo (2).txt")).unwrap(), b"two");
    assert!(!f.dir.join(PARTIAL_DIR).exists());
}

#[test]
fn paused_transfer_resumes_on_its_next_chunk() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let data = vec![0x5a; 32 * 1024 * 1024 + 1];
    let (tid, head, chunks) = f.sealed("three.bin", &data);
    assert_eq!(chunks.len(), 3);
    let t0 = Instant::now();
    let at = |secs| t0 + Duration::from_secs(secs);
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, t0).unwrap();
    let (n, bytes) = &chunks[0];
    t.serve(&object(tid, *n, bytes), &ctx, t0).unwrap();
    assert_eq!(t.expire(t0 + PROGRESS_TIMEOUT), 1);
    for (n, bytes) in &chunks[1..] {
        t.serve(&object(tid, *n, bytes), &ctx, at(121)).unwrap();
    }
    assert_eq!(std::fs::read(f.dir.join("three.bin")).unwrap(), data);
    assert!(!f.dir.join(PARTIAL_DIR).exists());
}

#[test]
fn parked_transfer_older_than_a_day_is_removed_at_start() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let staging = f.dir.join(PARTIAL_DIR);
    std::fs::create_dir_all(&staging).unwrap();
    let tid = [3u8; 16];
    let hex = hex::encode(tid);
    let files = [
        staging.join(format!("{hex}.head")),
        staging.join(format!("{hex}.next")),
        staging.join(format!("{hex}-0.partial")),
    ];
    for path in &files {
        std::fs::write(path, b"stale").unwrap();
        OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_hours(25))
            .unwrap();
    }
    let now = SystemTime::now();
    // Seen as old for the first time, and once more too soon.
    for wall in [now, now + Duration::from_hours(23)] {
        assert_eq!(super::remove_stale(&f.dir, wall), 0);
    }
    let mut t = Transfers::default();
    let wall = now + Duration::from_hours(25);
    assert!(t.start(&ctx, Instant::now(), wall).completed.is_empty());
    for path in &files {
        assert!(!path.exists(), "{path:?} was kept");
    }
    assert!(!staging.exists());
}

#[test]
fn a_clock_that_jumps_deletes_no_parked_transfer() {
    let f = Fixture::new();
    let (tid, head, _) = f.sealed("a.bin", b"test data");
    super::create(&f.dir, &tid, &head).unwrap();
    let now = SystemTime::now();
    let days = |n: u64| now + Duration::from_hours(24 * n + 1);
    // Ahead and back, twice; what the first jump left does not count for the second.
    for wall in [days(1), now, days(3), now, days(1)] {
        assert_eq!(super::remove_stale(&f.dir, wall), 0);
        assert!(super::exists(&f.dir, &tid));
    }
    // It goes on: the mark is of before.
    super::write_next(&f.dir, &tid, 1).unwrap();
    assert_eq!(super::remove_stale(&f.dir, now), 0);
    assert_eq!(super::remove_stale(&f.dir, days(3)), 0);
    assert_eq!(super::remove_stale(&f.dir, days(5)), 1);
}

#[test]
fn kill_after_link_before_record() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("a.bin", b"test data");
    let partials = park_complete(&f, tid, &head, chunks.len() as u64, &[b"test data"]);
    std::fs::hard_link(&partials[0], f.dir.join("a.bin")).unwrap();
    std::fs::remove_file(&partials[0]).unwrap();
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());
    let now = Instant::now();

    let completed = t.start(&ctx, now, SystemTime::now()).completed;
    assert_eq!(completed, vec![(vec!["a.bin".into()], 9)]);
    assert_eq!(file_names(&f.dir), vec!["a.bin"]);
    assert_one_ack(&mut t, tid);
    assert_recorded(&home, &tid);
    assert!(super::list(&f.dir).is_empty());
    assert!(!f.dir.join(PARTIAL_DIR).exists());

    let again = t
        .serve(&object(tid, 0, &head), &ctx, now + ASK_EVERY)
        .unwrap();
    assert!(matches!(again, Outcome::Idle));
    assert_one_ack(&mut t, tid);
    assert_eq!(file_names(&f.dir), vec!["a.bin"]);
}

#[cfg(unix)] // Windows moves the file: it never has two names.
#[test]
fn kill_between_link_and_unlink() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("a.bin", b"test data");
    let partials = park_complete(&f, tid, &head, chunks.len() as u64, &[b"test data"]);
    std::fs::hard_link(&partials[0], f.dir.join("a.bin")).unwrap();
    assert_eq!(crate::fsx::names(&partials[0]).unwrap(), 2);
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());

    let completed = t.start(&ctx, Instant::now(), SystemTime::now()).completed;
    assert_eq!(completed, vec![(vec!["a.bin".into()], 9)]);
    assert_eq!(file_names(&f.dir), vec!["a.bin"]);
    assert_eq!(std::fs::read(f.dir.join("a.bin")).unwrap(), b"test data");
    assert!(!partials[0].exists());
    assert_one_ack(&mut t, tid);
    assert_recorded(&home, &tid);
}

#[test]
fn kill_between_two_files() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed_many(&[("zero.txt", 3), ("one.txt", 3)], b"aaabbb");
    let partials = park_complete(&f, tid, &head, chunks.len() as u64, &[b"aaa", b"bbb"]);
    std::fs::hard_link(&partials[0], f.dir.join("zero.txt")).unwrap();
    std::fs::remove_file(&partials[0]).unwrap();
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());

    let completed = t.start(&ctx, Instant::now(), SystemTime::now()).completed;
    assert_eq!(
        completed,
        vec![(vec!["zero.txt".into(), "one.txt".into()], 6)]
    );
    assert_eq!(file_names(&f.dir), vec!["one.txt", "zero.txt"]);
    assert_eq!(std::fs::read(f.dir.join("zero.txt")).unwrap(), b"aaa");
    assert_eq!(std::fs::read(f.dir.join("one.txt")).unwrap(), b"bbb");
    assert_one_ack(&mut t, tid);
    assert_recorded(&home, &tid);
    assert!(!f.dir.join(PARTIAL_DIR).exists());
}

#[test]
fn nothing_linked_goes_the_normal_way() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("a.bin", b"fresh");
    let partials = park_complete(&f, tid, &head, chunks.len() as u64, &[b"fresh"]);
    std::fs::write(f.dir.join("a.bin"), b"previo").unwrap();
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());

    let completed = t.start(&ctx, Instant::now(), SystemTime::now()).completed;
    assert_eq!(completed, vec![(vec!["a (2).bin".into()], 5)]);
    assert_eq!(file_names(&f.dir), vec!["a (2).bin", "a.bin"]);
    assert_eq!(std::fs::read(f.dir.join("a.bin")).unwrap(), b"previo");
    assert_eq!(std::fs::read(f.dir.join("a (2).bin")).unwrap(), b"fresh");
    assert!(!partials[0].exists());
    assert_one_ack(&mut t, tid);
    assert_recorded(&home, &tid);
}

#[test]
fn kill_after_record() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("a.bin", b"test data");
    let partials = park_complete(&f, tid, &head, chunks.len() as u64, &[b"test data"]);
    std::fs::hard_link(&partials[0], f.dir.join("a.bin")).unwrap();
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut received = Received::open(&home, unix_now()).unwrap();
    received
        .add(Finished {
            transfer: tid,
            sender: f.sender.public(),
            manifest_hash: [2; 32],
            at: unix_now(),
            dir: f.dir.clone(),
        })
        .unwrap();
    let before = std::fs::read(home.join("received.json")).unwrap();
    let mut t = Transfers::new(received);

    let started = t.start(&ctx, Instant::now(), SystemTime::now());
    assert!(started.completed.is_empty());
    assert!(t.take_answers().is_empty());
    assert_eq!(file_names(&f.dir), vec!["a.bin"]);
    assert!(!partials[0].exists());
    assert!(super::list(&f.dir).is_empty());
    assert_eq!(std::fs::read(home.join("received.json")).unwrap(), before);
}

/// The move way, as on Windows and on file systems without hard links: the file is at its name, the
/// partial is gone and nothing was recorded.
#[test]
fn kill_between_move_and_record() {
    #[cfg(unix)]
    crate::fsx::NO_HARD_LINKS.set(true);
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("a.bin", b"test data");
    let partials = park_complete(&f, tid, &head, chunks.len() as u64, &[b"test data"]);
    assert!(crate::fsx::link_no_replace(&partials[0], &f.dir.join("a.bin")).unwrap());
    let home = f.dir.join("home");
    std::fs::create_dir(&home).unwrap();
    let mut t = Transfers::new(Received::open(&home, unix_now()).unwrap());

    let completed = t.start(&ctx, Instant::now(), SystemTime::now()).completed;
    assert_eq!(completed, vec![(vec!["a.bin".into()], 9)]);
    assert_eq!(file_names(&f.dir), vec!["a.bin"]);
    assert_eq!(std::fs::read(f.dir.join("a.bin")).unwrap(), b"test data");
    assert_one_ack(&mut t, tid);
    assert_recorded(&home, &tid);
}

#[test]
fn moving_never_replaces_a_file_of_the_same_name() {
    #[cfg(unix)]
    crate::fsx::NO_HARD_LINKS.set(true);
    let f = Fixture::new();
    let ctx = f.ctx();
    std::fs::write(f.dir.join("a.bin"), b"mine").unwrap();
    let (tid, head, chunks) = f.sealed("a.bin", b"test data");
    park_complete(&f, tid, &head, chunks.len() as u64, &[b"test data"]);
    let mut t = Transfers::default();

    let completed = t.start(&ctx, Instant::now(), SystemTime::now()).completed;
    assert_eq!(completed, vec![(vec!["a (2).bin".into()], 9)]);
    assert_eq!(std::fs::read(f.dir.join("a.bin")).unwrap(), b"mine");
    assert_eq!(
        std::fs::read(f.dir.join("a (2).bin")).unwrap(),
        b"test data"
    );
}

#[cfg(unix)] // A read-only folder refuses new names there.
#[test]
fn a_file_that_cannot_get_its_name_keeps_its_partial() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("a.bin", b"test data");
    let partials = park_complete(&f, tid, &head, chunks.len() as u64, &[b"test data"]);
    let normal = std::fs::metadata(&f.dir).unwrap().permissions();
    let mut read_only = normal.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&f.dir, read_only).unwrap();

    let mut t = Transfers::default();
    let completed = t.start(&ctx, Instant::now(), SystemTime::now()).completed;
    std::fs::set_permissions(&f.dir, normal).unwrap();
    assert!(completed.is_empty());
    assert_eq!(std::fs::read(&partials[0]).unwrap(), b"test data");

    let completed = t.start(&ctx, Instant::now(), SystemTime::now()).completed;
    assert_eq!(completed, vec![(vec!["a.bin".into()], 9)]);
}

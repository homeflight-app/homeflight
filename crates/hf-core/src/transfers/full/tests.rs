use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use super::*;
use crate::partial::FULL_AT;
use crate::partial::fixture::{Fixture, object};
use crate::transfers::Outcome;

#[test]
#[allow(clippy::cognitive_complexity)] // One disk, from full to empty.
fn a_disk_that_fills_up_keeps_what_came_and_goes_on_with_room() {
    let f = Fixture::new();
    let room = AtomicU64::new(u64::MAX);
    let free = |_: &Path| room.load(Relaxed);
    let ctx = Context {
        free: &free,
        ..f.ctx()
    };
    let data = vec![0x5a; 32 * 1024 * 1024 + 1];
    let (tid, head, chunks) = f.sealed("three.bin", &data);
    let chunk = |n: usize| object(tid, chunks[n].0, &chunks[n].1);
    let no_space = Reply::Decline {
        transfer: tid,
        reason: 3,
    };
    let t0 = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, t0).unwrap();
    t.serve(&chunk(0), &ctx, t0).unwrap();
    assert!(t.take_answers().is_empty());

    FULL_AT.set(20 * 1024 * 1024);
    room.store(0, Relaxed);
    let outcome = t.serve(&chunk(1), &ctx, t0);
    assert!(matches!(outcome, Err(Error::Io(e)) if is_full(&e)));
    FULL_AT.set(u64::MAX);
    let answers = t.take_answers();
    assert_eq!(answers.len(), 1);
    assert_eq!(answers[0].reply, no_space);
    assert_eq!(crate::parked::read_next(&f.dir, &tid).unwrap(), Some(1));

    // More of it is not taken, and one that starts over is told again.
    assert!(matches!(t.serve(&chunk(2), &ctx, t0), Ok(Outcome::Refused)));
    assert!(t.take_answers().is_empty());
    let again = t.serve(&object(tid, 0, &head), &ctx, t0);
    assert!(matches!(again, Ok(Outcome::Refused)));
    assert_eq!(t.take_answers()[0].reply, no_space);

    // Also by a round that starts now, and both go on.
    let mut round = Transfers::default();
    round.start(&ctx, t0, std::time::SystemTime::now());
    assert!(!round.is_active(&tid));
    assert_eq!(round.take_answers()[0].reply, no_space);

    for t in [&mut t, &mut round] {
        assert_eq!(t.next_look(), Some(t0 + EVERY));
        t.look_for_room(&ctx, t0 + EVERY);
        assert!(!t.is_active(&tid) && t.take_answers().is_empty());
    }
    room.store(u64::MAX, Relaxed);
    t.look_for_room(&ctx, t0 + EVERY * 2);
    let answers = t.take_answers();
    assert!(matches!(&answers[0].reply, Reply::Retry { chunks, .. } if *chunks == [2]));
    t.serve(&chunk(1), &ctx, t0).unwrap();
    assert_eq!(t.next_look(), None);
    let done = t.serve(&chunk(2), &ctx, t0).unwrap();
    assert!(matches!(done, Outcome::Done(..)));
    assert_eq!(std::fs::read(f.dir.join("three.bin")).unwrap(), data);
}

#[test]
fn a_disk_that_fills_up_again_is_looked_at_less_often() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("a.bin", b"content");
    let mut now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    for minutes in [1, 2, 4] {
        FULL_AT.set(0);
        let failed = t.serve(&object(tid, 1, &chunks[0].1), &ctx, now);
        assert!(failed.is_err());
        FULL_AT.set(u64::MAX);
        let next = t.next_look().unwrap();
        assert_eq!(next, now + EVERY * minutes);
        now = next;
        t.look_for_room(&ctx, now);
    }
}

type Chunks = Vec<(u64, Vec<u8>)>;

/// A transfer of three chunks of which the second found no room, its head and its chunks.
fn half_there<'a>(
    f: &'a Fixture,
    ctx: &Context<'a>,
    t0: Instant,
) -> (Transfers<'a>, Id16, Vec<u8>, Chunks) {
    let (tid, head, chunks) = f.sealed("three.bin", &vec![0x5a; 32 * 1024 * 1024 + 1]);
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), ctx, t0).unwrap();
    t.serve(&object(tid, 1, &chunks[0].1), ctx, t0).unwrap();
    FULL_AT.set(0);
    assert!(t.serve(&object(tid, 2, &chunks[1].1), ctx, t0).is_err());
    FULL_AT.set(u64::MAX);
    t.take_answers();
    (t, tid, head, chunks)
}

/// The minutes from `t0` on at which the chunk 2 is asked for, until nothing is looked at any more.
fn asks<'a>(t: &mut Transfers<'a>, ctx: &Context<'a>, t0: Instant) -> Vec<u64> {
    let mut at = Vec::new();
    while let Some(next) = t.next_look() {
        t.expire(next);
        t.look_for_room(ctx, next);
        for answer in t.take_answers() {
            assert!(matches!(answer.reply, Reply::Retry { chunks, .. } if chunks == [2]));
            at.push((next - t0).as_secs() / 60);
        }
    }
    at
}

/// The sender was not there when it was asked: also in a round that starts with the transfer on disk.
#[test]
fn a_sender_that_does_not_come_is_asked_again_until_it_keeps_nothing() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let t0 = Instant::now();
    let (mut t, ..) = half_there(&f, &ctx, t0);
    let mut round = Transfers::default();
    round.start(&ctx, t0, std::time::SystemTime::now());
    for t in [&mut t, &mut round] {
        let at = asks(t, &ctx, t0);
        // The round that starts lets it go after two minutes.
        assert!(at[0] <= 3 && at.len() > 48, "{at:?}");
        let last = at[at.len() - 1];
        assert!((47 * 60..48 * 60).contains(&last), "{at:?}");
        assert!(at.windows(2).all(|w| w[1] - w[0] <= 60), "{at:?}");
    }
}

#[test]
fn room_made_before_the_next_look_is_seen_when_the_sender_starts_over() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let t0 = Instant::now();
    let (mut t, tid, head, chunks) = half_there(&f, &ctx, t0);
    let again = t.serve(&object(tid, 0, &head), &ctx, t0);
    assert!(matches!(again, Ok(Outcome::Idle)));
    let answers = t.take_answers();
    assert!(matches!(&answers[0].reply, Reply::Retry { chunks, .. } if *chunks == [2]));
    for (n, bytes) in &chunks[1..] {
        t.serve(&object(tid, *n, bytes), &ctx, t0).unwrap();
    }
    assert!(f.dir.join("three.bin").exists());
}

/// The disk that filled up is unplugged for longer than until the next look.
#[cfg(target_os = "linux")]
#[test]
fn a_full_disk_that_goes_and_comes_back_goes_on() {
    use std::os::unix::fs::symlink;
    let elsewhere = tempfile::TempDir::new_in("/dev/shm").unwrap();
    let mut f = Fixture::new();
    let point = f.dir.join("disk");
    symlink(elsewhere.path(), &point).unwrap();
    std::fs::create_dir(point.join("in")).unwrap();
    f.dir = point.join("in");
    let ctx = Context {
        mount: Some(&point),
        free: &|_| u64::MAX,
        ..f.ctx()
    };
    let t0 = Instant::now();
    let (mut t, tid, ..) = half_there(&f, &ctx, t0);
    std::fs::remove_file(&point).unwrap();
    std::fs::create_dir_all(&f.dir).unwrap();
    for minutes in 1..5 {
        t.look_for_room(&ctx, t0 + EVERY * minutes);
    }
    assert!(t.disk_away() && t.take_answers().is_empty());
    std::fs::remove_dir_all(&point).unwrap();
    symlink(elsewhere.path(), &point).unwrap();
    assert!(t.disk_back(&ctx));
    t.look_for_room(&ctx, t0 + EVERY * 5);
    let answers = t.take_answers();
    assert_eq!(answers.len(), 1);
    assert!(matches!(&answers[0].reply, Reply::Retry { transfer, .. } if *transfer == tid));
}

/// One cut by a restart, whose sender goes on by itself, is not asked for again and again; nor is one that
/// found no space once more of it came.
#[test]
fn a_round_that_starts_asks_again_only_for_what_found_no_space() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let t0 = Instant::now();
    let looked_at = || {
        let mut round = Transfers::default();
        round.start(&ctx, t0, std::time::SystemTime::now());
        assert_eq!(round.active.len(), 1);
        round.next_look().is_some()
    };
    let (mut t, tid, _, chunks) = half_there(&f, &ctx, t0);
    assert!(looked_at());
    t.look_for_room(&ctx, t0 + EVERY);
    t.serve(&object(tid, 2, &chunks[1].1), &ctx, t0).unwrap();
    assert!(!looked_at());
}

#[test]
fn a_half_that_was_deleted_is_looked_at_less_and_less() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let t0 = Instant::now();
    let (mut t, tid, ..) = half_there(&f, &ctx, t0);
    parked::delete(&f.dir, &tid);
    let mut looks = 0;
    while let Some(next) = t.next_look() {
        t.look_for_room(&ctx, next);
        looks += 1;
    }
    assert!(looks < 60, "{looks}");
    assert!(t.take_answers().is_empty());
}

/// Minutes before its next look, which would refuse what the round has just asked for.
#[test]
fn a_round_that_starts_with_room_takes_what_it_asks_for() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let t0 = Instant::now();
    let (mut t, tid, _, chunks) = half_there(&f, &ctx, t0);
    t.start(&ctx, t0, std::time::SystemTime::now());
    let taken = t.serve(&object(tid, 2, &chunks[1].1), &ctx, t0);
    assert!(matches!(taken, Ok(Outcome::Idle)));
    assert_eq!(parked::read_next(&f.dir, &tid).unwrap(), Some(2));
}

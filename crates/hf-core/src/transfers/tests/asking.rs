//! What a receiver asks for again, and what a chunk sent again brings.

use std::time::Duration;

use super::*;

// What a sender that lost the answer does after its head: its last chunk.
#[test]
fn a_chunk_ahead_of_a_new_head_is_asked_for_the_first() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, _) = f.sealed("two.bin", b"test data");
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    t.serve(&object(tid, 2, b"x"), &ctx, now).unwrap();
    assert!(asks_for_chunk_one(&mut t, tid));
}

#[test]
fn a_chunk_sent_again_after_the_end_brings_the_ack_and_no_second_file() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("one.bin", b"test data");
    let now = Instant::now();
    let mut t = Transfers::default();
    let (n, bytes) = &chunks[0];
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let done = t.serve(&object(tid, *n, bytes), &ctx, now);
    assert!(matches!(done, Ok(Outcome::Done(..))));
    let _ = (t.take_answers(), t.received.take_fresh());
    // A sender sends it again seconds later, not at once.
    let later = now + Duration::from_secs(5);
    let again = t.serve(&object(tid, *n, bytes), &ctx, later);
    assert!(matches!(again, Ok(Outcome::Idle)));
    assert!(matches!(&t.take_answers()[..], [a] if matches!(a.reply, Reply::Ack { .. })));
    assert!(t.received.take_fresh().is_empty());
    let files = std::fs::read_dir(&f.dir).unwrap().flatten();
    assert_eq!(files.filter(|e| e.path().is_file()).count(), 1);
}

// A chunk whose bytes did not come whole is handed on empty.
#[test]
fn a_chunk_that_did_not_come_whole_is_asked_for_each_time_up_to_three() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("half.bin", b"test data");
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    assert!(!asks_for_chunk_one(&mut t, tid));
    for asks in [true, true, true, false] {
        t.serve(&object(tid, 1, b""), &ctx, now).unwrap();
        assert_eq!(asks_for_chunk_one(&mut t, tid), asks);
    }
    // It counted against nothing: the chunk is still taken.
    let (n, bytes) = &chunks[0];
    let done = t.serve(&object(tid, *n, bytes), &ctx, now);
    assert!(matches!(done, Ok(Outcome::Done(..))));
}

#[test]
fn a_round_asks_for_what_was_left_half_done_and_not_held() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, _) = f.sealed("halves.bin", b"test data");
    let now = Instant::now();
    let mut before = Transfers::default();
    before.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    drop(before);
    let mut t = Transfers::default();
    t.start(&ctx, now, SystemTime::now());
    assert!(!asks_for_chunk_one(&mut t, tid));
    t.ask_half_done(now, |held| *held == tid);
    assert!(!asks_for_chunk_one(&mut t, tid));
    t.ask_half_done(now, |_| false);
    assert!(asks_for_chunk_one(&mut t, tid));
}

#[test]
fn a_chunk_that_comes_twice_in_the_middle_is_written_once() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let data: Vec<u8> = (0..16 * 1024 * 1024 + 9)
        .map(|i| u8::try_from(i % 251).unwrap())
        .collect();
    let (tid, head, chunks) = f.sealed("two.bin", &data);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
    let chunk = |n: usize| object(tid, chunks[n].0, &chunks[n].1);
    t.serve(&chunk(0), &ctx, now).unwrap();
    // By the other way, or again after a lost answer: whatever is said of it, nothing is written.
    let _ = t.serve(&chunk(0), &ctx, now);
    let done = t.serve(&chunk(1), &ctx, now);
    assert!(matches!(done, Ok(Outcome::Done(..))), "{:?}", done.err());
    assert_eq!(std::fs::read(f.dir.join("two.bin")).unwrap(), data);
}

/// The last chunk went with its connection, unread: its sender was told that it arrived.
#[test]
fn a_head_that_comes_again_by_the_direct_path_asks_for_a_lost_chunk() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks) = f.sealed("one.bin", b"test data");
    let mut t = Transfers::default();
    let mut now = Instant::now();
    let by = |pipe| {
        let mut head = object(tid, 0, &head);
        head.pipe = pipe;
        head
    };
    t.serve(&by(false), &ctx, now).unwrap();
    // The chunk may be right behind.
    t.serve(&by(false), &ctx, now).unwrap();
    assert!(!asks_for_chunk_one(&mut t, tid));
    now += ASK_EVERY;
    // The relay has it still.
    t.serve(&by(true), &ctx, now).unwrap();
    assert!(!asks_for_chunk_one(&mut t, tid));
    for asks in [true, true, true, false] {
        t.serve(&by(false), &ctx, now).unwrap();
        assert_eq!(asks_for_chunk_one(&mut t, tid), asks);
        t.serve(&by(false), &ctx, now).unwrap();
        assert!(!asks_for_chunk_one(&mut t, tid), "twice at once");
        now += ASK_EVERY;
    }
    let (n, bytes) = &chunks[0];
    let done = t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
    assert!(matches!(done, Outcome::Done(..)));
}

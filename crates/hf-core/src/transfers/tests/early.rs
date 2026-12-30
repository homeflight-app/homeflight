//! Chunks that come by the pipe before their turn.

use std::time::Duration;

use super::*;
use crate::os_transfer::{is_staged, next_staged};
use crate::source::Incoming;

fn piped(tid: Id16, n: u64, bytes: &[u8]) -> Incoming {
    let mut early = object(tid, n, bytes);
    early.pipe = true;
    early
}

type Chunks = Vec<(u64, Vec<u8>)>;

/// The id, head and chunks of a sealed file of three chunks, and what it holds.
fn three(f: &Fixture) -> (Id16, Vec<u8>, Chunks, Vec<u8>) {
    let data: Vec<u8> = (0..=250).cycle().take(32 * 1024 * 1024 + 1).collect();
    let (tid, head, chunks) = f.sealed("three.bin", &data);
    assert_eq!(chunks.len(), 3);
    (tid, head, chunks, data)
}

/// What the receive loop does before it waits for another object.
fn take_staged<'a>(t: &mut Transfers<'a>, ctx: &Context<'a>, now: Instant) -> Option<Outcome> {
    let mut last = None;
    while let Some(object) = next_staged(ctx) {
        last = Some(t.serve(&object, ctx, now).unwrap());
    }
    last
}

#[test]
fn chunks_3_2_1_give_the_whole_file_and_one_ack() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks, data) = three(&f);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&piped(tid, 0, &head), &ctx, now).unwrap();
    for (n, bytes) in chunks[1..].iter().rev() {
        t.serve(&piped(tid, *n, bytes), &ctx, now).unwrap();
        assert!(is_staged(&f.dir, tid, *n));
        assert!(take_staged(&mut t, &ctx, now).is_none(), "not its turn");
    }
    assert_eq!(t.take_answers().len(), 1, "the first is asked for once");
    t.serve(&piped(tid, 1, &chunks[0].1), &ctx, now).unwrap();
    // Neither a lost copy nor a new round asks for what waits on disk.
    t.serve(&piped(tid, 2, b""), &ctx, now).unwrap();
    t.ask_half_done(now, |_| false);
    assert!(t.take_answers().is_empty());
    let done = take_staged(&mut t, &ctx, now);
    assert!(matches!(done, Some(Outcome::Done(..))));
    assert_eq!(std::fs::read(f.dir.join("three.bin")).unwrap(), data);
    let answers = t.take_answers();
    assert!(matches!(&answers[..], [a] if matches!(a.reply, Reply::Ack { .. })));
    assert!(!f.dir.join(PARTIAL_DIR).exists());
}

#[test]
fn a_wrong_early_chunk_is_not_kept() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, mut chunks, _) = three(&f);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&piped(tid, 0, &head), &ctx, now).unwrap();
    // One that does not come by the pipe is not kept either: its sender goes in order.
    t.serve(&object(tid, 3, &chunks[2].1), &ctx, now).unwrap();
    assert!(!is_staged(&f.dir, tid, 3));
    // Right, but in the place of another; past the end; and broken.
    t.serve(&piped(tid, 3, &chunks[1].1), &ctx, now).unwrap();
    t.serve(&piped(tid, 4, &chunks[1].1), &ctx, now).unwrap();
    chunks[1].1[100] ^= 1;
    t.serve(&piped(tid, 2, &chunks[1].1), &ctx, now).unwrap();
    for n in 2..=4 {
        assert!(!is_staged(&f.dir, tid, n), "{n}");
    }
    assert!(asks_for_chunk_one(&mut t, tid));
}

#[test]
fn early_chunks_outlive_a_restart() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks, data) = three(&f);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&piped(tid, 0, &head), &ctx, now).unwrap();
    for (n, bytes) in &chunks[1..] {
        t.serve(&piped(tid, *n, bytes), &ctx, now).unwrap();
    }
    drop(t);
    let mut t = Transfers::default();
    assert!(t.start(&ctx, now, SystemTime::now()).dropped.is_empty());
    t.serve(&piped(tid, 1, &chunks[0].1), &ctx, now).unwrap();
    assert!(matches!(
        take_staged(&mut t, &ctx, now),
        Some(Outcome::Done(..))
    ));
    assert_eq!(std::fs::read(f.dir.join("three.bin")).unwrap(), data);
}

// The sender gives up on a chunk asked for a fourth time.
#[test]
fn a_kept_chunk_has_the_missing_one_asked_for_three_times_at_most() {
    let f = Fixture::new();
    let ctx = f.ctx();
    let (tid, head, chunks, _) = three(&f);
    let now = Instant::now();
    let mut t = Transfers::default();
    t.serve(&piped(tid, 0, &head), &ctx, now).unwrap();
    let mut asked = 0;
    for secs in 0..30 {
        let at = now + Duration::from_secs(secs);
        t.serve(&piped(tid, 3, &chunks[2].1), &ctx, at).unwrap();
        asked += t.take_answers().len();
    }
    assert_eq!(asked, 3);
}

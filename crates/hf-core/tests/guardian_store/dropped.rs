//! A hold that cannot take an object it was promised is dropped, and its sender is told.

use std::path::Path;

use hf_proto::common::Id16;

use super::common::trio::trio;
use super::{CHUNK, Sender, held, stored, until};

/// Offers the hold `tid`, lets `spoil` at it, sends `chunk` and expects one `decline` with `reason`.
async fn dropped_on_chunk(tid: Id16, spoil: impl Fn(&Path), chunk: &[u8], reason: u64) {
    let t = trio().await;
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    b.offer(&b.instructions(tid)).await;
    stored(&t, tid).await;
    spoil(&held(&t, tid));
    b.put(tid, 1, chunk).await;
    assert_eq!(b.declined().await, (tid, reason));
    until(|| !held(&t, tid).exists()).await;
    // Once: the next answer is the one to a later offer.
    b.put(tid, 2, CHUNK).await;
    let mut refused = b.instructions([9; 16]);
    refused.objects = 4;
    b.offer(&refused).await;
    assert_eq!(b.declined().await, ([9; 16], 2));
    t.a.stop().await;
}

#[cfg(target_os = "linux")] // /dev/full is Linux's always-full file to fail every write.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_whose_object_cannot_be_written_is_declined() {
    // Every write to it fails for lack of space.
    let full = |dir: &Path| {
        std::fs::remove_file(dir.join("spool")).unwrap();
        std::os::unix::fs::symlink("/dev/full", dir.join("spool")).unwrap();
    };
    dropped_on_chunk([1; 16], full, CHUNK, 3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_sent_more_than_it_promised_is_declined() {
    dropped_on_chunk([1; 16], |_| {}, &[7; 2001], 2).await;
}

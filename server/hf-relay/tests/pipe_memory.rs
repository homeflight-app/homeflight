//! A 200 MiB object streams through the pipe in bounded memory (wire.md §8.6 rule 5). This runs alone in its
//! process so that the peak resident size is the relay's, the test client's and nothing else's.
#![cfg(target_os = "linux")] // It reads /proc/self.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::many_single_char_names,
    clippy::format_collect
)]

#[path = "pipe_client/mod.rs"]
mod client;
mod common;

use client::{Source, T, connected, owner, pattern, put_headers, rig, send, target};
use hf_crypto::keys::MailboxKey;

const SIZE: u64 = 200 << 20;

fn kib(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn a_200_mib_object_streams_with_the_relay_under_32_mib_of_rss() {
    let r = rig(|c| {
        c.dev = true;
        c.limits.pipe_object_max = 256 << 20;
        c.limits.pipe_wait_secs = 30;
    })
    .await;
    let _dev = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let expected = (0..SIZE / (1 << 20)).fold(0u64, |sum, i| {
        pattern(1 << 20, i << 20)
            .iter()
            .fold(sum, |s, b| s.wrapping_add(u64::from(*b)))
    });
    // Reset the peak to the current size: what grows from here is the transfer's.
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    let before = kib("VmRSS:");
    let (addr, t) = (r.server.addr, target(&who, &T, 1));
    let put = tokio::spawn(async move {
        send(addr, "PUT", &t, &put_headers(1, &[]), Source::Pattern(SIZE)).await
    });
    let t = target(&who, &T, 1);
    let get = send(
        addr,
        "GET",
        &t,
        &owner(&r, &who, "GET", &t, &[]),
        Source::Bytes(vec![]),
    )
    .await;
    assert_eq!(get.status, 200);
    let (count, sum) = get.drain().await;
    assert_eq!((count, sum), (SIZE, expected));
    assert_eq!(put.await.unwrap().status, 200);
    let peak = kib("VmHWM:");
    eprintln!("rss before {before} KiB, peak {peak} KiB");
    assert!(peak < 32 * 1024, "peak RSS {peak} KiB");
}

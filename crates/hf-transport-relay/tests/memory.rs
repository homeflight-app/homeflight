//! 200 MiB stream through the pipe in objects of the §6.1 maximum and this process, relay included, peaks
//! under 32 MiB.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use common::*;
use hf_transport_relay::token_hash;
use tokio::io::AsyncReadExt;

const SIZE: u64 = 200 << 20;
/// The largest object: §6.1 allows a chunk object of 16 MiB plus its 16 KiB.
const OBJECT: u64 = 16 << 20;
const TOKEN: [u8; 16] = [9; 16];

// Only Linux tells a process its peak memory and can restart it; the transfer itself is tested everywhere.
#[cfg(target_os = "linux")]
fn kib(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with(field)).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[tokio::test]
async fn two_hundred_mib_stream_in_bounded_client_memory() {
    let r = rig(|c| {
        c.dev = true;
        c.limits.pipe_wait_secs = 30;
    })
    .await;
    let (receiver, rx) = client(&r, 1).await;
    receiver.register_tokens(&[token_hash(&TOKEN)], &[]);
    let (sender, tx) = client(&r, 2).await;
    for _ in 0..100 {
        if sender
            .presence(&mailbox_id(1), &TOKEN)
            .await
            .unwrap()
            .is_some()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // The peak counts from here: what grows is the transfer's.
    #[cfg(target_os = "linux")]
    std::fs::write("/proc/self/clear_refs", "5").unwrap();
    // Object n is one chunk: the total goes as several objects, each within the §6.1 maximum.
    let id = mailbox_id(1);
    let (mut left, mut n) = (SIZE, 0u64);
    while left > 0 {
        n += 1;
        let len = left.min(OBJECT);
        left -= len;
        let put = sender.send_object(&id, &T, n, &TOKEN, len, tokio::io::repeat(7).take(len));
        let get = async {
            let mut sink = tokio::io::sink();
            receiver.recv_object(&T, n, None, &mut sink).await.unwrap()
        };
        let (put, got) = tokio::join!(put, get);
        put.unwrap();
        assert_eq!(got.length, len);
    }
    #[cfg(target_os = "linux")]
    {
        let peak = kib("VmHWM:");
        eprintln!("peak {peak} KiB");
        assert!(peak < 32 * 1024, "peak RSS {peak} KiB");
    }
    drop((rx, tx));
}

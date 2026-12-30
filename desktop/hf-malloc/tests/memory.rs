//! What the process still holds once large buffers are freed. Alone in its file: the setting is the process's.
#![cfg(all(target_os = "linux", target_env = "gnu"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

const MIB: usize = 1024 * 1024;

/// The memory of this process that is in RAM, in MiB.
fn held() -> usize {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    let kib = line.split_whitespace().nth(1).unwrap();
    kib.parse::<usize>().unwrap() / 1024
}

#[test]
fn freed_buffers_go_back_to_the_system() {
    assert!(hf_malloc::give_back_large());
    // The first one freed is what makes glibc keep the next ones.
    drop(vec![1u8; 16 * MIB]);
    let before = held();
    let buffers: Vec<_> = (0..6).map(|_| vec![1u8; 16 * MIB]).collect();
    // Something small that lives on after them, as in the app: the heap cannot shrink below it.
    let small: Vec<_> = (0..64).map(|_| vec![1u8; 4096]).collect();
    assert!(held() >= before + 90, "the buffers are in use");
    drop(buffers);
    let after = held();
    assert!(
        after < before + 16,
        "{before} MiB before, {after} MiB after"
    );
    drop(small);
}

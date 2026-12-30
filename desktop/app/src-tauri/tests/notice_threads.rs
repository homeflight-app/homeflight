//! What fifty notices that nobody touches leave behind in the process. It shows them on the screen.
#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use homeflight_lib::notices::{About, Notice, link, toast};

/// The threads, handles and private bytes of this process, as Windows counts them.
fn held() -> Vec<u64> {
    let wanted = format!(
        "$p = Get-Process -Id {}; $p.Threads.Count, $p.HandleCount, $p.PrivateMemorySize64",
        std::process::id()
    );
    let told = Command::new("powershell")
        .args(["-NoProfile", "-Command", &wanted])
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&told.stdout);
    told.split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect()
}

fn show(n: usize) {
    let notice = Notice::new(About::Other, format!("Homeflight test {n}"), String::new());
    toast::send(toast::POWERSHELL, &link::xml(&notice, false)).unwrap();
}

#[test]
#[ignore = "shows fifty notices on the screen"]
fn fifty_notices_leave_no_thread() {
    // The first one loads what stays for all.
    show(0);
    sleep(Duration::from_secs(5));
    let before = held();
    for n in 1..=50 {
        show(n);
        sleep(Duration::from_millis(100));
    }
    sleep(Duration::from_secs(15));
    let after = held();
    eprintln!("threads, handles, private bytes: {before:?} then {after:?}");
    assert!(after[0] <= before[0] + 5, "threads: {before:?} {after:?}");
    assert!(after[1] <= before[1] + 50, "handles: {before:?} {after:?}");
}

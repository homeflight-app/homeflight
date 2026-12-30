//! Memory of the rate-limit tables under a flood of one million made-up push tokens. Run with
//! `cargo test --release -p hf-push --test flood_memory -- --ignored --nocapture`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stdout)]

use hf_push::limits::Limiter;

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
#[ignore = "measures memory; run on its own in release"]
fn a_million_distinct_tokens_stay_within_the_cap() {
    let cap = 100_000;
    let before = rss_kib();
    let limiter = Limiter::new(cap);
    let started = std::time::Instant::now();
    let mut allowed = 0u64;
    for i in 0..1_000_000u64 {
        let now = 1_000_000 + i / 300; // about 300 requests a second, under an hour in all
        if let Ok(r) = limiter.reserve(1, &i.to_be_bytes(), Some(&[1; 16]), now) {
            limiter.sent(&r);
            allowed += 1;
        }
    }
    let grown = rss_kib().saturating_sub(before);
    println!(
        "1000000 tokens: {} keys held, {allowed} allowed, RSS +{} MiB, {:?}",
        limiter.len(),
        grown / 1024,
        started.elapsed()
    );
    assert!(limiter.len() <= 2 * cap);
    assert!(grown < 64 * 1024, "RSS grew {grown} KiB");
}

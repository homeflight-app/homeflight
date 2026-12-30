use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use tokio::time::Instant;

use super::*;

async fn after(seconds: f64, value: bool) -> bool {
    sleep(Duration::from_secs_f64(seconds)).await;
    value
}

/// The way picked when the direct path answers `up` after `connect` seconds and the phone shows at the
/// relay after `shows` asks: what was said, whether direct, whether it rang, and how long it took.
async fn pick(connect: f64, up: bool, woke: bool, shows: u32) -> (Option<bool>, bool, bool, u128) {
    let called = AtomicBool::new(false);
    let asked = AtomicU32::new(0);
    let started = Instant::now();
    let bell = async {
        called.store(true, Ordering::Relaxed);
        woke
    };
    let present = || {
        let n = asked.fetch_add(1, Ordering::Relaxed) + 1;
        async move { n >= shows }
    };
    let (said, direct) = first_way(DIRECT_FIRST, after(connect, up), bell, |w| *w, present).await;
    let took = started.elapsed().as_millis();
    (said, direct, called.load(Ordering::Relaxed), took)
}

#[tokio::test(start_paused = true)]
async fn a_direct_path_that_answers_in_time_rings_nobody() {
    assert_eq!(pick(0.2, true, true, 99).await, (None, true, false, 200));
}

#[tokio::test(start_paused = true)]
async fn a_direct_path_that_fails_at_once_is_rung_at_once() {
    assert_eq!(
        pick(0.0, false, true, 99).await,
        (Some(true), false, true, 0)
    );
}

#[tokio::test(start_paused = true)]
async fn a_slow_direct_path_still_carries_it_after_the_ring() {
    assert_eq!(
        pick(5.5, true, true, 99).await,
        (Some(true), true, true, 5_500)
    );
}

#[tokio::test(start_paused = true)]
async fn the_pipe_does_not_wait_for_the_direct_path_to_give_up() {
    assert_eq!(
        pick(10.0, false, true, 1).await,
        (Some(true), false, true, 550)
    );
    assert_eq!(
        pick(10.0, false, true, 99).await,
        (Some(true), false, true, 10_000)
    );
}

#[tokio::test(start_paused = true)]
async fn without_a_wake_the_direct_path_is_waited_for() {
    assert_eq!(
        pick(8.0, true, false, 1).await,
        (Some(false), true, true, 8_000)
    );
}

/// One that answers slowly on this network is not rung.
#[tokio::test(start_paused = true)]
async fn a_near_phone_has_longer_to_answer() {
    let bell = async {};
    let ways = first_way(
        NEAR_FIRST,
        after(1.9, true),
        bell,
        |(): &()| true,
        || async { false },
    );
    assert_eq!(ways.await, (None, true));
}

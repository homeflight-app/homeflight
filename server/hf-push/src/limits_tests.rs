#![allow(clippy::unwrap_used)]

use super::*;

fn ok(l: &Limiter, token: &[u8], r: u8, now: u64) -> bool {
    l.reserve(1, token, Some(&[r; 16]), now)
        .map(|res| l.sent(&res))
        .is_ok()
}

#[test]
fn both_limits_hold_and_the_window_slides() {
    let l = Limiter::new(1000);
    assert!((0..PER_RELATION).all(|i| ok(&l, b"t", 1, 100 + i as u64)));
    assert!(!ok(&l, b"t", 1, 200));
    assert!(
        l.reserve(2, b"t", Some(&[1; 16]), 200).is_ok(),
        "another service"
    );
    assert!(
        ok(&l, b"t", 1, 100 + u64::from(WINDOW) + 5),
        "window passed"
    );
    let l = Limiter::new(1000);
    for i in 0..PER_TOKEN {
        assert!(ok(&l, b"t", u8::try_from(i).unwrap(), 10));
    }
    assert!(!ok(&l, b"t", 99, 11), "the limit of the token");
}

#[test]
fn a_full_table_evicts_the_least_recently_used_and_new_keys_stay_capped() {
    let l = Limiter::new(50);
    for i in 0..20_000u32 {
        let _ = ok(&l, &i.to_be_bytes(), 1, 10);
    }
    assert!(l.len() <= 100, "tables stay capped: {}", l.len());
    // An honest token not seen before gets its full allowance.
    for _ in 0..PER_RELATION {
        assert!(ok(&l, b"honest", 1, 20));
    }
    assert!(!ok(&l, b"honest", 1, 20), "the limit of the relation");
    assert!(ok(&l, b"honest", 2, 20), "new relation");
    let l = Limiter::new(50);
    for i in 0..30u8 {
        let _ = ok(&l, &i.to_be_bytes(), 1, 10);
    }
    for i in 0..PER_TOKEN {
        let relation = u8::try_from(i).unwrap();
        assert!(ok(&l, b"honest", relation, 20), "push {i}");
    }
    assert!(!ok(&l, b"honest", 111, 20), "the limit of the token");
}

#[test]
fn a_full_table_evicts_the_least_recently_used_entry() {
    let l = Limiter::new(2);
    assert!(ok(&l, b"a", 1, 10));
    assert!(ok(&l, b"b", 1, 20));
    assert!(ok(&l, b"a", 1, 30));
    assert!(ok(&l, b"c", 1, 40));
    assert!(ok(&l, b"a", 1, 50));
    assert!((0..PER_RELATION - 3).all(|i| ok(&l, b"a", 1, 60 + i as u64)));
    assert!(!ok(&l, b"a", 1, 80), "a kept its counts");
    assert!(ok(&l, b"b", 1, 90), "b was evicted and starts fresh");
}

fn flood(l: &Limiter, from: u64, count: u64) {
    for i in from..from + count {
        let _ = l.reserve(1, &i.to_be_bytes(), Some(&[1; 16]), 20 + i % 1000);
    }
}

#[test]
fn a_token_at_its_cap_stays_limited_through_a_flood_of_made_up_keys() {
    let l = Limiter::new(100);
    assert!((0..PER_RELATION).all(|_| ok(&l, b"victim", 1, 10)));
    assert!(!ok(&l, b"victim", 1, 10), "victim is at its cap");
    flood(&l, 0, 20_000);
    assert!(!ok(&l, b"victim", 1, 500), "still limited after the flood");
    assert!(l.len() <= 300, "tables stay capped: {}", l.len());
    // An honest token not seen before still gets its allowance while there is evictable room.
    assert!((0..PER_RELATION).all(|_| ok(&l, b"honest", 1, 600)));
    assert!(!ok(&l, b"honest", 1, 600), "the limit of the relation");
}

#[test]
#[ignore = "timing; run with cargo test --release -p hf-push --lib -- --ignored"]
fn a_flood_of_a_million_keys_keeps_a_capped_token_limited_fast() {
    let l = Limiter::new(100);
    assert!((0..PER_RELATION).all(|_| ok(&l, b"victim", 1, 10)));
    let started = std::time::Instant::now();
    flood(&l, 0, 1_000_000);
    let elapsed = started.elapsed();
    // Generous 30 s wall-clock bound (took 11 s on a loaded machine); the work per insert is bounded
    // by a_table_full_of_limiting_keys_refuses_new_ones_with_a_bounded_scan, which counts steps.
    assert!(elapsed.as_secs() < 30, "flood took {elapsed:?}");
    assert!(!ok(&l, b"victim", 1, 500), "still limited after the flood");
    assert!((0..PER_RELATION).all(|_| ok(&l, b"honest", 1, 600)));
}

#[test]
fn a_table_full_of_limiting_keys_refuses_new_ones_with_a_bounded_scan() {
    let l = Limiter::new(1000);
    for i in 0..1000u32 {
        assert!((0..PER_RELATION).all(|_| ok(&l, &i.to_be_bytes(), 1, 10)));
    }
    INDEX_STEPS.with(|c| c.set(0));
    for i in 0..10_000u32 {
        assert!(
            matches!(
                l.reserve(1, &(1_000_000 + i).to_be_bytes(), Some(&[1; 16]), 20),
                Err(PushOutcome::RateLimited)
            ),
            "new key {i} is refused while all are limiting"
        );
    }
    let steps = INDEX_STEPS.with(std::cell::Cell::get);
    assert!(steps > 0, "victim search was counted");
    assert!(
        steps <= 10_000 * EVICTION_SCAN,
        "each insert looks at no more than {EVICTION_SCAN} index entries: {steps}"
    );
}

#[test]
fn a_token_in_back_off_is_not_evicted() {
    let l = Limiter::new(2);
    let r = [1; 16];
    let res = l.reserve(1, b"victim", Some(&r), 100).unwrap();
    l.failed(&res);
    for i in 0..100u64 {
        let _ = l.reserve(1, &i.to_be_bytes(), Some(&[1; 16]), 105);
    }
    assert!(
        matches!(
            l.reserve(1, b"victim", Some(&r), 108),
            Err(PushOutcome::ProviderError)
        ),
        "still in back-off"
    );
}

#[test]
fn a_rejected_push_keeps_its_slot_and_backs_off() {
    let l = Limiter::new(100);
    let r = [1; 16];
    // The back-offs of six rejections fit in the window; the other places are taken before.
    assert!((0..PER_RELATION - 6).all(|_| ok(&l, b"t", 1, 100)));
    let res = l.reserve(1, b"t", Some(&r), 100).unwrap();
    l.rejected(&res);
    assert!(
        matches!(
            l.reserve(1, b"t", Some(&r), 109),
            Err(PushOutcome::ProviderError)
        ),
        "in back-off for 10 s"
    );
    let mut now = 110;
    for i in 0..5 {
        let res = l.reserve(1, b"t", Some(&r), now).unwrap();
        l.rejected(&res);
        now += 10 * (1 << (i + 1));
    }
    assert!(
        matches!(
            l.reserve(1, b"t", Some(&r), now),
            Err(PushOutcome::RateLimited)
        ),
        "the rejections kept their slots"
    );
}

#[test]
fn a_failed_push_gives_its_slot_back_and_backs_off() {
    let l = Limiter::new(100);
    let r = [1; 16];
    let res = l.reserve(1, b"t", Some(&r), 100).unwrap();
    l.failed(&res);
    assert!(
        matches!(
            l.reserve(1, b"t", Some(&r), 105),
            Err(PushOutcome::ProviderError)
        ),
        "in back-off for 10 s"
    );
    let res = l.reserve(1, b"t", Some(&r), 110).unwrap();
    l.failed(&res);
    assert!(l.reserve(1, b"t", Some(&r), 125).is_err(), "then 20 s");
    let mut now = 131;
    for _ in 0..PER_RELATION {
        let res = l.reserve(1, b"t", Some(&r), now).unwrap();
        l.sent(&res);
        now += 1;
    }
    assert!(
        matches!(
            l.reserve(1, b"t", Some(&r), now),
            Err(PushOutcome::RateLimited)
        ),
        "the two failures did not count"
    );
}

#[test]
fn an_unavailable_push_gives_its_slot_back_without_back_off() {
    let l = Limiter::new(100);
    let res = l.reserve(1, b"t", Some(&[1; 16]), 100).unwrap();
    l.unavailable(&res);
    for i in 0..PER_RELATION {
        assert!(ok(&l, b"t", 1, 100 + i as u64), "push {i}");
    }
    assert!(!ok(&l, b"t", 1, 100), "all fit and then it is limited");
}

#[test]
fn the_places_of_a_key_used_for_days_stay_right() {
    let mut t = Times::<3>::EMPTY;
    let day = 24 * 3600;
    for now in (1..5 * day).step_by(1200) {
        t.take(now);
        assert_eq!(t.live(now), 3.min(1 + now as usize / 1200), "at {now}");
    }
    let last = 5 * day + 10 * day;
    assert_eq!(t.live(last), 0);
    t.take(last);
    t.take(last + 1);
    t.give_back(last);
    assert_eq!(t.live(last + 1), 1);
}

#[test]
fn an_hour_later_the_sweep_leaves_nothing_of_a_token() {
    let l = Limiter::new(100);
    let hour = u64::from(WINDOW);
    assert!(ok(&l, b"sent", 1, 100));
    let failed = l.reserve(1, b"failed", Some(&[1; 16]), 100).unwrap();
    l.failed(&failed);
    let mut now = 100;
    for _ in 0..8 {
        // The longest back-off, 10 minutes, is not kept longer than the rest.
        let failed = l.reserve(1, b"often", Some(&[1; 16]), now).unwrap();
        l.failed(&failed);
        now += u64::from(BACKOFF_MAX);
    }
    let last = now - u64::from(BACKOFF_MAX);
    l.sweep(99 + hour);
    assert!(!l.is_empty(), "a push still counts for its whole hour");
    assert!(ok(&l, b"other", 1, last));
    l.sweep(last + hour);
    assert_eq!(l.len(), 0, "table entries");
    let g = l.inner();
    let index = g.relation.index.len() + g.token.index.len() + g.backoff.index.len();
    assert_eq!(index, 0, "and their places in the index");
}

#[test]
fn the_sweep_deletes_the_old_times_of_a_token_still_in_use() {
    let l = Limiter::new(100);
    assert!(ok(&l, b"t", 1, 100));
    assert!(ok(&l, b"t", 1, 2000));
    l.sweep(100 + u64::from(WINDOW));
    let g = l.inner();
    let times = g.token.map.values().next().unwrap().value;
    assert_eq!(times.at.iter().filter(|t| **t != 0).count(), 1);
    drop(g);
    assert_eq!(l.len(), 2);
}

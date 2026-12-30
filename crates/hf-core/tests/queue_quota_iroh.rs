//! The relay's daily limit when a send goes by iroh through it: the same one as the pipe's, with the same end.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use common::{
    CHILD, Relay, Restartable, delivered, options, paired_cores_on, pipe_only, run_child, state_of,
    until,
};
use hf_core::api::{Core, Event, FileSource};
use hf_crypto::ids::mailbox_id;
use hf_crypto::keys::{MailboxKey, Signer};
use hf_delivery::{SendState, WaitReason};
use hf_relay::quota::Payer;

const MIB: u64 = 1024 * 1024;
const DAY: u64 = 24 * 3600;

/// Whether this is the process that runs the test `name`: how it reaches the others is set for a whole one.
fn in_child(name: &str, ways: &str) -> bool {
    let child = std::env::var_os(CHILD).is_some();
    if !child {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_NO_LAN", ways),
        ];
        run_child(name, &envs);
    }
    child
}

fn quota(state: &SendState) -> bool {
    matches!(state, SendState::Waiting(WaitReason::QuotaToday(_)))
}

/// Waits for `done` as [`until`] does, but for longer: iroh takes a while to give a way up, sometimes twice.
async fn at_last(core: &Core, id: &str, done: fn(&SendState) -> bool) {
    let waited = async {
        while !done(&state_of(core, id)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_mins(3), waited).await;
    assert!(waited.is_ok(), "stays {:?}", state_of(core, id));
}

async fn pair(quota: u64) -> (Core, Core, Relay) {
    let (a, b, relay) = paired_cores_on(Restartable::start_with_iroh(quota)).await;
    a.start().await;
    b.start().await;
    while !(a.diagnostics().relay_connected && b.diagnostics().relay_connected) {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (a, b, relay)
}

/// Bytes that a wrong order or a hole would change.
fn content(len: u64) -> Vec<u8> {
    let words = (0..len / 8).flat_map(|n| n.wrapping_mul(0x9E37_79B9_7F4A_7C15).to_be_bytes());
    words.collect()
}

async fn send(relay: &Relay, a: &Core, len: u64) -> String {
    let path = relay.homes.path().join("big");
    fs::write(&path, content(len)).unwrap();
    let files = vec![FileSource::Path(path)];
    a.send_files("b", files).await.unwrap()
}

fn arrived(relay: &Relay, len: u64) {
    let got = fs::read(relay.homes.path().join("b/inbox/big")).unwrap();
    assert!(got == content(len));
}

/// What the relay has carried since the last time it was asked.
fn carried(relay: &Relay) -> u64 {
    let line = relay.server.state().counters.take_line();
    let bytes = line.split("pipe_bytes=").nth(1).unwrap();
    bytes.split(' ').next().unwrap().parse().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_meets_the_limit_by_iroh_ends_waiting_for_another_day() {
    let name = "a_send_that_meets_the_limit_by_iroh_ends_waiting_for_another_day";
    if !in_child(name, "relay") {
        return;
    }
    let (a, b, mut relay) = pair(3 * MIB).await;
    // By iroh, since the pipe would refuse the whole object at once and carry nothing.
    let began = Instant::now();
    let id = send(&relay, &a, 5 * MIB).await;
    at_last(&a, &id, quota).await;
    eprintln!("the limit was told after {:?}", began.elapsed());
    let first = carried(&relay);
    assert!(first > 2 * MIB, "it went by iroh: {first}");
    // It rests there: it says nothing else, and little goes on.
    relay.a_events.waiting();
    tokio::time::sleep(Duration::from_mins(2)).await;
    assert!(quota(&state_of(&a, &id)));
    for event in relay.a_events.waiting() {
        if let Event::Transfer(told) = event {
            assert!(quota(&told.state), "{:?}", told.state);
        }
    }
    let after = carried(&relay);
    eprintln!("{first} bytes, and {after} in the two minutes after");
    assert!(
        first + after <= 2 * (3 * MIB + 3 * MIB / 10),
        "both mailboxes' limits"
    );
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_limit_spent_two_devices_still_find_the_direct_way() {
    let name = "with_the_limit_spent_two_devices_still_find_the_direct_way";
    // They know of each other only through the relay.
    if !in_child(name, "1") {
        return;
    }
    let (a, b, relay) = paired_cores_on(Restartable::start_with_iroh(20 * MIB)).await;
    let (state, now) = (
        relay.server.state(),
        relay.server.time().load(Ordering::Relaxed),
    );
    // The address of both is over its limit, ten times that of a mailbox.
    let ip = relay.server.addr.ip();
    let tag = state.limits.ip_tag(ip, now).unwrap();
    for n in 0..10 {
        let other = Payer::free([n; 16]).with_ip(ip, tag);
        let object = ([n; 16], 0, 20 * MIB);
        state.quota.charge(&other, object, tag, now).unwrap();
    }
    a.start().await;
    b.start().await;
    let id = send(&relay, &a, 40 * MIB).await;
    until(&a, &id, delivered).await;
    arrived(&relay, 40 * MIB);
    let carried = carried(&relay);
    assert!(carried < MIB, "directly, not through the relay: {carried}");
    let again = a.forecast("b", 40 * MIB).await.unwrap();
    assert_eq!(again.phrases[0].key, "plan.now", "no limit for that way");
    a.stop().await;
    b.stop().await;
}

/// Where the homes of a send of several days are, for the process of each day.
const HOMES: &str = "HF_TEST_QUOTA_HOMES";
/// And whether it is the last.
const LAST: &str = "HF_TEST_QUOTA_LAST";

/// One day of the send: its two devices connect, and it goes on until the limit, or its end on the `last`.
async fn a_day(homes: &str, last: bool) {
    let home = |name| options(&Path::new(homes).join(name)).0;
    let (a, b) = (
        Core::open(home("a")).unwrap(),
        Core::open(home("b")).unwrap(),
    );
    a.start().await;
    b.start().await;
    let sent = a.transfers().pop().map(|sent| sent.id);
    let id = if let Some(id) = sent {
        id
    } else {
        let files = vec![FileSource::Path(Path::new(homes).join("big"))];
        a.send_files("b", files).await.unwrap()
    };
    // Yesterday's limit is still what it says until its first try of today.
    let todays = |state: &SendState| matches!(state, SendState::Waiting(WaitReason::QuotaToday(resets)) if *resets > hf_core::state::now());
    at_last(&a, &id, if last { delivered } else { todays }).await;
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_larger_than_a_days_limit_arrives_in_parts_over_the_days() {
    let name = "a_send_larger_than_a_days_limit_arrives_in_parts_over_the_days";
    if let Ok(homes) = std::env::var(HOMES) {
        let last = std::env::var(LAST).is_ok_and(|last| last == "true");
        return a_day(&homes, last).await;
    }
    let (a, b, relay) = paired_cores_on(Restartable::start_with_quota(Some(20 * MIB))).await;
    pipe_only(&a, &relay.server.url).await;
    pipe_only(&b, &relay.server.url).await;
    drop((a, b));
    let homes = relay.homes.path();
    fs::write(homes.join("big"), content(50 * MIB)).unwrap();
    let time = relay.server.time();
    let first = time.load(Ordering::Relaxed);
    let mailbox = common::push::state(&homes.join("b")).mailbox;
    let mailbox = MailboxKey::from_seed(&hex::decode(mailbox).unwrap().try_into().unwrap());
    let receiver = Payer::free(mailbox_id(&mailbox.public()));
    for day in 0..3 {
        time.store(first + day * DAY, Ordering::Relaxed);
        let envs = [
            (HOMES, homes.to_str().unwrap()),
            (LAST, &(day == 2).to_string()),
            ("HF_CLI_TEST_NOW_OFFSET", &(day * DAY).to_string()),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_NO_LAN", "1"),
        ];
        run_child(name, &envs);
        // Not what passed: an object asked for again while it was on its way passes twice, and costs once.
        let left = relay
            .server
            .state()
            .quota
            .status(&receiver, first + day * DAY)
            .left;
        let charged = 20 * MIB - left;
        let part = if day < 2 {
            15 * MIB..=20 * MIB
        } else {
            10 * MIB..=20 * MIB
        };
        assert!(part.contains(&charged), "day {day}: {charged}");
        assert_eq!(homes.join("b/inbox/big").exists(), day == 2, "day {day}");
    }
    arrived(&relay, 50 * MIB);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_that_met_the_limit_by_iroh_goes_on_directly_the_same_day() {
    let name = "a_send_that_met_the_limit_by_iroh_goes_on_directly_the_same_day";
    if let Ok(homes) = std::env::var(HOMES) {
        let last = std::env::var(LAST).is_ok_and(|last| last == "true");
        return a_day(&homes, last).await;
    }
    let (a, b, relay) = paired_cores_on(Restartable::start_with_iroh(3 * MIB)).await;
    drop((a, b));
    let homes = relay.homes.path();
    fs::write(homes.join("big"), content(30 * MIB)).unwrap();
    relay.server.tick();
    let _ = carried(&relay);
    // First only the relay reaches the other; then the two are near, and know of it only through the relay.
    for (ways, last) in [("relay", "false"), ("1", "true")] {
        let began = Instant::now();
        let envs = [
            (HOMES, homes.to_str().unwrap()),
            (LAST, last),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_NO_LAN", ways),
        ];
        run_child(name, &envs);
        // Past the while in which nothing goes, not to wait for it.
        relay.server.time().fetch_add(100, Ordering::Relaxed);
        eprintln!("{ways}: {:?}, {} bytes", began.elapsed(), carried(&relay));
    }
    arrived(&relay, 30 * MIB);
}

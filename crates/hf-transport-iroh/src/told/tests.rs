use std::time::Duration;

use iroh::SecretKey;

use super::*;
use crate::peers::{MAX_ADDRS, MAX_PEERS};

fn peer() -> (EndpointId, String) {
    let id = SecretKey::generate().public();
    let name = data_encoding::BASE32_NOPAD.encode(id.as_bytes());
    (id, name.to_ascii_lowercase())
}

fn say(told: &Told, instance: &str, addrs: &[&str], now: Instant) {
    let addrs: Vec<String> = addrs.iter().map(ToString::to_string).collect();
    told.found_at(instance, &addrs, now);
}

fn known(told: &Told, id: EndpointId, now: Instant) -> Vec<String> {
    let mut found = told.resolve_at(id, now);
    let addrs = found.try_recv().unwrap_or_default();
    addrs.iter().map(ToString::to_string).collect()
}

#[test]
fn keeps_addresses_each_with_its_port_and_ignores_what_does_not_parse() {
    let (told, now) = (Told::default(), Instant::now());
    let (id, name) = peer();
    let said = [
        "192.168.1.5:4000",
        "[fd00::5]:4001",
        "[fe80::1]:4000",
        "my-phone.local:4000",
        "192.168.1.5",
        "0.0.0.0:4000",
        "192.168.1.6:0",
    ];
    say(&told, &name, &said, now);
    assert_eq!(
        known(&told, id, now),
        ["192.168.1.5:4000", "[fd00::5]:4001"]
    );
    // Nothing usable is not the same as gone.
    say(&told, &name, &["[fe80::1]:4000"], now);
    assert_eq!(known(&told, id, now).len(), 2);
    say(&told, &name, &[], now);
    assert!(known(&told, id, now).is_empty());
    say(&told, "not-an-id", &["192.168.1.5:4000"], now);
    say(&told, &format!("{name}.local"), &["192.168.1.5:4000"], now);
    assert!(known(&told, id, now).is_empty());
}

#[test]
fn forgets_after_two_minutes_without_news() {
    let (told, start) = (Told::default(), Instant::now());
    let (id, name) = peer();
    let after = |s| start + Duration::from_secs(s);
    say(&told, &name, &["10.0.0.1:1"], start);
    say(&told, &name, &["10.0.0.1:1"], after(100));
    assert_eq!(known(&told, id, after(219)).len(), 1);
    assert!(known(&told, id, after(220)).is_empty());
}

#[test]
fn is_bounded_and_takes_new_peers_once_old_ones_lapse() {
    let (told, start) = (Told::default(), Instant::now());
    let many: Vec<String> = (1..=40).map(|n| format!("10.0.0.{n}:1")).collect();
    let many: Vec<&str> = many.iter().map(String::as_str).collect();
    let (first, name) = peer();
    say(&told, &name, &many, start);
    assert_eq!(known(&told, first, start).len(), MAX_ADDRS);
    for _ in 1..MAX_PEERS {
        say(&told, &peer().1, &["10.0.0.1:1"], start);
    }
    let (late, name) = peer();
    say(&told, &name, &["10.0.0.2:1"], start);
    assert!(known(&told, late, start).is_empty());
    let later = start + Duration::from_secs(121);
    say(&told, &name, &["10.0.0.2:1"], later);
    assert_eq!(known(&told, late, later).len(), 1);
}

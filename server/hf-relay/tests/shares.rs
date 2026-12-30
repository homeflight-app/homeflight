//! What one source may take of what all share: the table of watches and the connections.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
#[path = "fake_push/mod.rs"]
mod push;

use std::net::{IpAddr, Ipv6Addr};

use common::{START, config};
use hf_proto::Error;
use hf_relay::limits::Limits;
use hf_relay::watches::{NewPairWatch, NewWatch, Watches};
use push::wake_token;

fn v6(a: u16, b: u16, c: u16, d: u16) -> IpAddr {
    IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 1))
}

/// A watch numbered `n` posted from `ip`.
fn watch(limits: &Limits, ip: IpAddr, n: u32) -> NewWatch {
    NewWatch {
        mailbox: [1; 16],
        hash: *blake3::hash(&n.to_be_bytes()).as_bytes(),
        token: wake_token(1),
        notice: None,
        expires: START + 100,
        ip: limits.ip_tag(ip, START).unwrap(),
        subscriber: limits.subscriber_tag(ip, START).unwrap(),
    }
}

/// Which of the watches `numbers` are there.
fn there(table: &Watches, numbers: impl Iterator<Item = u32>) -> usize {
    let hashes: Vec<_> = numbers
        .map(|n| *blake3::hash(&n.to_be_bytes()).as_bytes())
        .collect();
    table.due(&[1; 16], &hashes, START).len()
}

#[test]
fn a_48_with_a_watch_from_each_of_its_64s_does_not_push_out_the_others() {
    let limits = Limits::new(&config().limits);
    let table = Watches::new(200);
    let honest: IpAddr = "198.51.100.7".parse().unwrap();
    for n in 0..2 {
        table.add(watch(&limits, honest, n)).unwrap();
    }
    for n in 0..1000u16 {
        _ = table.add(watch(&limits, v6(0x2a00, 1, 1, n), 100 + u32::from(n)));
    }
    // Neither the /48 itself nor somebody else who finds the table full costs the honest one a watch.
    let newcomer = "203.0.113.5".parse().unwrap();
    table.add(watch(&limits, newcomer, 50)).unwrap();
    assert_eq!(table.len(), 200);
    assert_eq!(there(&table, 0..2), 2, "the honest watches");
    assert_eq!(there(&table, 50..51), 1, "the newcomer's");
}

#[test]
fn a_48_holds_256_watches_of_both_kinds_and_a_64_only_64() {
    let limits = Limits::new(&config().limits);
    let table = Watches::new(10_000);
    let pair = |n: u16| NewPairWatch {
        nameplate: format!("{n:022}"),
        hash: [1; 32],
        token: wake_token(1),
        notice: None,
        expires: START + 100,
        ip: limits.ip_tag(v6(0x2a00, 1, 1, n), START).unwrap(),
        subscriber: limits.subscriber_tag(v6(0x2a00, 1, 1, n), START).unwrap(),
    };
    for n in 0..100 {
        table.add_pair(pair(n), START).unwrap();
    }
    let taken = (100..1000u16)
        .filter(|n| {
            table
                .add(watch(&limits, v6(0x2a00, 1, 1, *n), u32::from(*n)))
                .is_ok()
        })
        .count();
    assert_eq!(taken, 156);
    assert_eq!(table.add_pair(pair(5000), START), Err(Error::RateLimited));
    table.add_pair(pair(7), START).expect("its own again");
    let other = watch(&limits, v6(0x2a00, 1, 2, 1), 5000);
    table.add(other).expect("another /48");
    let one = v6(0x2a00, 1, 3, 1);
    let taken = (6000..6100)
        .filter(|n| table.add(watch(&limits, one, *n)).is_ok())
        .count();
    assert_eq!(taken, 64);
}

/// Many people may be behind it: one who posts 64 leaves room for the rest.
#[test]
fn an_ipv4_address_holds_640_watches_and_the_table_its_cap() {
    let limits = Limits::new(&config().limits);
    let table = Watches::new(1000);
    let taken = |ip: &str, first: u32| {
        let ip = ip.parse().unwrap();
        let posts = first..first + 700;
        posts
            .filter(|n| table.add(watch(&limits, ip, *n)).is_ok())
            .count()
    };
    assert_eq!(taken("198.51.100.7", 0), 640);
    assert_eq!(taken("::ffff:198.51.100.7", 1000), 0, "the same address");
    // The other takes the free ones, and then those of the one that holds the most, until both hold the same.
    assert!(taken("203.0.113.5", 2000) >= 499);
    assert_eq!(table.len(), 1000);
}

#[test]
fn an_ipv4_address_holds_200_connections_and_an_ipv6_prefix_50() {
    let limits = Limits::new(&config().limits);
    let open = |ip: IpAddr| -> usize {
        let held: Vec<_> = (0..300)
            .map_while(|_| limits.open_connection(ip, START).ok())
            .collect();
        held.len()
    };
    assert_eq!(open("198.51.100.7".parse().unwrap()), 200);
    assert_eq!(open("::ffff:198.51.100.7".parse().unwrap()), 200);
    assert_eq!(open(v6(0x2a00, 1, 1, 1)), 50);
}

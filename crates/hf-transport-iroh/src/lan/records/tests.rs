use std::str::FromStr;
use std::time::Duration;

use hickory_proto::op::{Message, MessageType, OpCode};
use hickory_proto::rr::rdata::{A, AAAA, PTR, SRV};
use hickory_proto::rr::{DNSClass, Name, RData, Record};
use iroh::SecretKey;

use super::*;

mod fixes;

const SERVICE: &str = "_irohv1._udp.local.";

fn label(n: u16) -> String {
    let mut seed = [5; 32];
    seed[..2].copy_from_slice(&n.to_le_bytes());
    let id = SecretKey::from_bytes(&seed).public();
    data_encoding::BASE32_NOPAD
        .encode(id.as_bytes())
        .to_ascii_lowercase()
}

fn name(s: &str) -> Name {
    Name::from_str(s).unwrap()
}

fn record(owner: &str, ttl: u32, data: RData) -> Record {
    Record::from_rdata(name(owner), ttl, data)
}

fn ptr(n: u16, ttl: u32) -> Record {
    let target = name(&format!("{}.{SERVICE}", label(n)));
    record(SERVICE, ttl, RData::PTR(PTR(target)))
}

fn srv(n: u16, host: &str, port: u16, ttl: u32) -> Record {
    let owner = format!("{}.{SERVICE}", label(n));
    record(&owner, ttl, RData::SRV(SRV::new(0, 0, port, name(host))))
}

fn a(host: &str, ip: &str, ttl: u32) -> Record {
    record(host, ttl, RData::A(A(ip.parse().unwrap())))
}

fn aaaa(host: &str, ip: &str) -> Record {
    record(host, 120, RData::AAAA(AAAA(ip.parse().unwrap())))
}

/// A response with `answers` and `additionals`.
fn packet(answers: &[Record], additionals: &[Record]) -> Vec<u8> {
    let mut m = Message::new(0, MessageType::Response, OpCode::Query);
    m.add_answers(answers.to_vec());
    m.add_additionals(additionals.to_vec());
    m.to_vec().unwrap()
}

fn flushed(mut r: Record) -> Record {
    r.dns_class = DNSClass::Unknown(0x8001);
    r
}

fn me() -> Records {
    Records::new(&label(0))
}

/// What the last of `heard` said of `n`, as text.
fn said(heard: &[Heard], n: u16) -> Option<Vec<String>> {
    let (_, addrs) = heard.iter().rev().find(|(id, _)| *id == label(n))?;
    let mut text: Vec<String> = addrs
        .iter()
        .map(|(ip, port)| std::net::SocketAddr::new(*ip, *port).to_string())
        .collect();
    text.sort();
    Some(text)
}

#[test]
fn finds_srv_and_address_in_either_section() {
    let (s, h) = (
        srv(1, "phone.local.", 4000, 120),
        a("phone.local.", "10.0.0.7", 120),
    );
    let v6 = aaaa("phone.local.", "fd00::7");
    let local = aaaa("phone.local.", "fe80::7");
    let want = Some(vec![
        "10.0.0.7:4000".to_owned(),
        "[fd00::7]:4000".to_owned(),
    ]);
    for (answers, additionals) in [
        (
            vec![
                ptr(1, 4500),
                s.clone(),
                h.clone(),
                v6.clone(),
                local.clone(),
            ],
            vec![],
        ),
        (
            vec![ptr(1, 4500)],
            vec![s.clone(), h.clone(), v6.clone(), local.clone()],
        ),
        (vec![s.clone()], vec![h.clone(), v6.clone()]),
        (vec![h.clone(), v6.clone()], vec![s.clone()]),
    ] {
        let heard = me().take(&packet(&answers, &additionals), Instant::now());
        assert_eq!(said(&heard, 1), want);
    }
}

#[test]
fn joins_packets_in_any_order_with_upper_case_and_cache_flush() {
    let owner = format!("{}._IROHV1._UDP.LOCAL.", label(1).to_uppercase());
    let target = name("Anas-iPhone.local.");
    let s = flushed(record(
        &owner,
        120,
        RData::SRV(SRV::new(0, 0, 4000, target)),
    ));
    let h = flushed(a("anas-iphone.LOCAL.", "10.0.0.7", 120));
    let want = Some(vec!["10.0.0.7:4000".to_owned()]);
    for (one, two) in [(&s, &h), (&h, &s)] {
        let mut records = me();
        let now = Instant::now();
        records.take(&packet(std::slice::from_ref(one), &[]), now);
        let heard = records.take(&packet(&[], std::slice::from_ref(two)), now);
        assert_eq!(said(&heard, 1), want);
    }
}

#[test]
fn a_flush_replaces_an_old_address_and_a_goodbye_or_the_ttl_removes() {
    let mut records = me();
    let start = Instant::now();
    let after = |s| start + Duration::from_secs(s);
    let s = srv(1, "p.local.", 1, 120);
    records.take(
        &packet(&[s.clone(), a("p.local.", "10.0.0.1", 120)], &[]),
        start,
    );
    let new = flushed(a("p.local.", "10.0.0.2", 120));
    let heard = records.take(&packet(&[new], &[]), after(5));
    assert_eq!(said(&heard, 1), Some(vec!["10.0.0.2:1".to_owned()]));
    let heard = records.take(&packet(&[ptr(1, 0)], &[]), after(6));
    assert_eq!(said(&heard, 1), Some(vec![]));
    // And by time alone; a stranger's year counts as 75 minutes.
    records.take(
        &packet(&[s, a("p.local.", "10.0.0.1", 31_000_000)], &[]),
        after(7),
    );
    assert!(records.tick(after(100)).is_empty());
    assert_eq!(said(&records.tick(after(128)), 1), Some(vec![]));
    let long = srv(2, "q.local.", 1, 31_000_000);
    let q = a("q.local.", "10.0.0.3", 31_000_000);
    records.take(&packet(&[long, q], &[]), after(200));
    assert!(records.tick(after(200 + 4499)).is_empty());
    assert_eq!(said(&records.tick(after(200 + 4501)), 2), Some(vec![]));
}

#[test]
fn hears_neither_itself_nor_questions_nor_other_services() {
    let mut records = me();
    let now = Instant::now();
    let h = a("p.local.", "10.0.0.1", 120);
    assert!(
        records
            .take(&packet(&[srv(0, "p.local.", 1, 120), h.clone()], &[]), now)
            .is_empty()
    );
    let other = record(
        "x._http._tcp.local.",
        120,
        RData::SRV(SRV::new(0, 0, 80, name("p.local."))),
    );
    let wrong = record("short._irohv1._udp.local.", 120, other.data.clone());
    assert!(records.take(&packet(&[other, wrong], &[]), now).is_empty());
    let mut query = Message::new(0, MessageType::Query, OpCode::Query);
    query.add_answers([srv(1, "p.local.", 1, 120), h]);
    assert!(records.take(&query.to_vec().unwrap(), now).is_empty());
}

#[test]
fn asks_only_for_what_is_missing_and_not_for_ever() {
    let mut records = me();
    let now = Instant::now();
    assert!(records.ask(now).is_none());
    records.take(&packet(&[ptr(1, 4500)], &[]), now);
    let asked = |r: &mut Records| {
        let bytes = r.ask(Instant::now())?;
        let m = Message::from_vec(&bytes).unwrap();
        assert_eq!(m.metadata.message_type, MessageType::Query);
        Some(
            m.queries
                .iter()
                .map(|q| q.query_type().to_string())
                .collect::<Vec<_>>(),
        )
    };
    for _ in 0..3 {
        assert_eq!(asked(&mut records).unwrap(), ["SRV"]);
    }
    assert!(records.ask(now).is_none());
    records.take(&packet(&[srv(1, "p.local.", 1, 120)], &[]), now);
    assert_eq!(asked(&mut records).unwrap(), ["A", "AAAA"]);
    records.take(&packet(&[a("p.local.", "10.0.0.1", 120)], &[]), now);
    assert!(records.ask(now).is_none());
    // Lapsed while the PTR lives on: asked for anew.
    records.tick(now + Duration::from_secs(121));
    assert_eq!(asked(&mut records).unwrap(), ["SRV"]);
    records.take(&packet(&[srv(1, "p.local.", 1, 120)], &[]), now);
    records.take(&packet(&[a("p.local.", "10.0.0.1", 120)], &[]), now);
    for n in 2..40 {
        records.take(&packet(&[ptr(n, 4500)], &[]), now);
    }
    assert_eq!(asked(&mut records).unwrap().len(), 8);
}

#[test]
fn every_table_is_bounded_under_a_flood() {
    let mut records = me();
    let now = Instant::now();
    let many: Vec<Record> = (0..60)
        .map(|n| a("p.local.", &format!("10.0.1.{n}"), 120))
        .collect();
    records.take(&packet(&[srv(1, "p.local.", 1, 120)], &many), now);
    for port in 2..20 {
        records.take(&packet(&[srv(1, "p.local.", port, 120)], &[]), now);
    }
    for n in 0..600 {
        let host = format!("h{n}.local.");
        records.take(&packet(&[a(&host, "10.0.0.1", 120)], &[]), now);
    }
    let heard = records.take(&packet(&[ptr(1, 4500)], &[]), now);
    assert!(heard.is_empty(), "nothing changed");
    assert!(records.hosts.len() <= 256);
    assert!(!records.full());
    for n in 2..600 {
        records.take(
            &packet(&[srv(n, &format!("s{n}.local."), 1, 120)], &[]),
            now,
        );
    }
    assert_eq!(records.instances.len(), 256);
    assert!(records.hosts.len() <= 256);
    assert!(records.full());
}

#[test]
fn malicious_packets_are_ignored() {
    let mut records = me();
    let now = Instant::now();
    let header = |answers: u16| {
        let mut h = vec![0, 0, 0x84, 0, 0, 0];
        h.extend(answers.to_be_bytes());
        h.extend([0, 0, 0, 0]);
        h
    };
    let with = |counts: u16, body: &[u8]| [header(counts), body.to_vec()].concat();
    let mut packets = vec![
        vec![],
        vec![0xff; 9000],
        vec![0; 9000],
        header(u16::MAX),
        // A name pointing at itself, forward, and past the end.
        with(1, &[0xc0, 12, 0, 1, 0, 1]),
        with(1, &[0xc0, 40, 0, 1, 0, 1]),
        with(1, &[0xff, 0xff, 0, 1, 0, 1]),
        // A record claiming more data than there is.
        with(1, &[0, 0, 1, 0, 1, 0, 0, 0, 1, 0xff, 0xff, 1]),
        with(u16::MAX, &[0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 4, 1, 2, 3, 4]),
    ];
    // Labels without end, and a long chain of pointers, each to the one before.
    packets.push(with(1, &[1; 8900]));
    let mut chain = vec![0, 0, 16, 0, 1, 0, 0, 0, 1, 0, 0];
    let len = 8000u16;
    chain[9..11].copy_from_slice(&len.to_be_bytes());
    chain.push(0);
    for at in 0..len / 2 {
        let back = if at == 0 { 12 } else { 23 + 1 + (at - 1) * 2 };
        chain.extend((0xc000 | back).to_be_bytes());
    }
    packets.push(with(2, &chain));
    for bytes in packets {
        assert!(records.take(&bytes, now).is_empty());
    }
    assert!(records.instances.is_empty() && records.hosts.is_empty());
}

/// Real packets from macOS, one per line in hex; blank lines and `#` are skipped. Not there yet: until then
/// NO REAL APPLE PACKET IS TESTED.
#[test]
fn the_captured_apple_packets() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/apple-mdns.txt");
    let Ok(text) = std::fs::read_to_string(path) else {
        #[allow(clippy::explicit_write)]
        {
            use std::io::Write;
            writeln!(
                std::io::stderr(),
                "\nNOT TESTED: no real Apple packet ({path})"
            )
            .unwrap();
        }
        return;
    };
    let mut records = me();
    let mut heard = Vec::new();
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let hex: String = line.split_whitespace().collect();
        let bytes = data_encoding::HEXLOWER_PERMISSIVE
            .decode(hex.as_bytes())
            .unwrap();
        heard.extend(records.take(&bytes, Instant::now()));
    }
    assert!(
        heard.iter().any(|(_, addrs)| !addrs.is_empty()),
        "nothing found"
    );
}

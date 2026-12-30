//! What the second reading asked for.

use hickory_proto::op::{Message, MessageType};

use super::*;

fn text(heard: &[Heard], n: u16) -> Vec<String> {
    let (_, addrs) = heard.iter().rev().find(|(id, _)| *id == label(n)).unwrap();
    addrs
        .iter()
        .map(|(ip, port)| std::net::SocketAddr::new(*ip, *port).to_string())
        .collect()
}

fn id_of(n: u16) -> iroh::EndpointId {
    label(n).parse().unwrap()
}

#[test]
fn strangers_never_take_the_place_of_a_paired_phone() {
    let paired = id_of(1000);
    let allow = Allow(std::sync::Arc::new(move |id: &iroh::EndpointId| {
        *id == paired
    }));
    let (p, s, h) = (
        ptr(1000, 4500),
        srv(1000, "phone.local.", 4000, 120),
        a("phone.local.", "10.0.0.7", 120),
    );
    for order in [[&p, &s, &h], [&s, &p, &h], [&h, &s, &p]] {
        let mut records = Records::only(&label(0), allow.clone());
        let now = Instant::now();
        for n in 1..=300 {
            let host = format!("s{n}.local.");
            let many: Vec<Record> = (0..8)
                .map(|i| a(&format!("h{n}-{i}.local."), "10.0.1.1", 120))
                .collect();
            let theirs = [
                ptr(n, 4500),
                srv(n, &host, 1, 120),
                a(&host, "10.0.1.2", 120),
            ];
            records.take(&packet(&theirs, &many), now);
        }
        let mut heard = Vec::new();
        for record in order {
            heard.extend(records.take(&packet(std::slice::from_ref(record), &[]), now));
        }
        assert_eq!(said(&heard, 1000), Some(vec!["10.0.0.7:4000".to_owned()]));
        assert_eq!(records.instances.len(), 1);
        assert!(!records.full());
    }
}

#[test]
fn says_only_what_changed() {
    let (mut records, now) = (me(), Instant::now());
    let both = packet(
        &[srv(1, "p.local.", 1, 120)],
        &[a("p.local.", "10.0.0.1", 120)],
    );
    assert_eq!(records.take(&both, now).len(), 1);
    assert!(records.take(&both, now).is_empty());
}

#[test]
fn the_newest_port_and_address_come_first_and_the_oldest_go() {
    let (mut records, now) = (me(), Instant::now());
    let host = a("p.local.", "10.0.0.1", 120);
    records.take(&packet(&[srv(1, "p.local.", 1, 120), host], &[]), now);
    let heard = records.take(&packet(&[srv(1, "p.local.", 2, 120)], &[]), now);
    assert_eq!(text(&heard, 1), ["10.0.0.1:2", "10.0.0.1:1"]);
    for n in 2..=17 {
        let new = a("p.local.", &format!("10.0.0.{n}"), 120);
        let heard = records.take(&packet(&[new], &[]), now);
        assert_eq!(text(&heard, 1)[0], format!("10.0.0.{n}:2"));
    }
}

#[test]
fn a_flush_leaves_what_another_interface_said() {
    let (mut records, start) = (me(), Instant::now());
    let (one, two) = ("10.0.0.1".parse().unwrap(), "10.1.0.1".parse().unwrap());
    let s = srv(1, "p.local.", 1, 120);
    let first = flushed(a("p.local.", "10.0.0.1", 120));
    records.take_from(&packet(&[s, first], &[]), one, start);
    let second = flushed(a("p.local.", "10.1.0.1", 120));
    let later = start + Duration::from_secs(5);
    let heard = records.take_from(&packet(&[second], &[]), two, later);
    assert_eq!(said(&heard, 1).unwrap(), ["10.0.0.1:1", "10.1.0.1:1"]);
}

#[test]
fn a_goodbye_creates_and_evicts_nothing() {
    let (mut records, now) = (me(), Instant::now());
    for n in 1..=256 {
        records.take(&packet(&[ptr(n, 4500)], &[]), now);
    }
    records.take(
        &packet(
            &[srv(300, "g.local.", 1, 0)],
            &[a("g.local.", "10.0.0.1", 0)],
        ),
        now,
    );
    assert!(!records.instances.contains_key(&label(300)));
    assert!(records.hosts.is_empty());
    assert_eq!(records.instances.len(), 256);
}

#[test]
fn a_repeated_srv_is_not_asked_about_for_ever_but_again_after_a_minute() {
    let (mut records, start) = (me(), Instant::now());
    let s = flushed(srv(1, "p.local.", 1, 4500));
    let after = |secs| start + Duration::from_secs(secs);
    let mut asked = 0;
    for second in 0..30 {
        records.take(&packet(std::slice::from_ref(&s), &[]), after(second * 2));
        asked += usize::from(records.ask(after(second * 2)).is_some());
    }
    assert_eq!(asked, 3);
    records.take(&packet(std::slice::from_ref(&s), &[]), after(125));
    assert!(records.ask(after(125)).is_some());
}

#[test]
fn does_not_ask_for_ipv6_of_a_host_with_ipv4() {
    let (mut records, now) = (me(), Instant::now());
    let h = a("p.local.", "10.0.0.1", 120);
    records.take(&packet(&[srv(1, "p.local.", 1, 120), h], &[]), now);
    assert!(records.ask(now).is_none());
}

#[test]
fn greets_with_a_question_for_the_service() {
    let m = Message::from_vec(&hello().unwrap()).unwrap();
    assert_eq!(m.metadata.message_type, MessageType::Query);
    assert_eq!(m.queries[0].name(), &name(SERVICE));
    assert_eq!(m.queries[0].query_type().to_string(), "PTR");
}

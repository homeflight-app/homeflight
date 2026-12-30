//! Real sockets on this machine's network.

use std::net::{SocketAddr, UdpSocket};
use std::str::FromStr;
use std::time::Duration;

use hickory_proto::op::{Message, MessageType, OpCode};
use hickory_proto::rr::rdata::{A, SRV};
use hickory_proto::rr::{Name, RData, Record};
use iroh::address_lookup::{AddressLookup, EndpointData};
use iroh::{SecretKey, TransportAddr};
use socket2::{Domain, Protocol, Socket, Type};

use super::super::{Lan, Listed, start};
use super::*;
use crate::Allow;

const GROUP: (Ipv4Addr, u16) = (Ipv4Addr::new(224, 0, 0, 251), 5353);

/// A socket like a system daemon's.
fn daemon() -> UdpSocket {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).unwrap();
    socket.set_reuse_address(true).unwrap();
    #[cfg(unix)]
    socket.set_reuse_port(true).unwrap();
    let any: SocketAddr = (Ipv4Addr::UNSPECIFIED, 5353).into();
    socket.bind(&any.into()).unwrap();
    let _ = socket.join_multicast_v4(&GROUP.0, &Ipv4Addr::UNSPECIFIED);
    socket.set_multicast_loop_v4(true).unwrap();
    socket.into()
}

fn label(id: iroh::EndpointId) -> String {
    data_encoding::BASE32_NOPAD
        .encode(id.as_bytes())
        .to_ascii_lowercase()
}

#[tokio::test(flavor = "multi_thread")]
async fn hears_a_daemon_that_answers_in_pieces() {
    let shared = Arc::new(Shared::new(SecretKey::generate().public()));
    let peer = SecretKey::generate().public();
    let ear = Ear::open(&shared, &[], &BTreeSet::new(), &[]).expect("no ear");
    let mut found = shared.resolve(peer);
    let daemon = daemon();
    let name = |s: &str| Name::from_str(s).unwrap();
    let instance = name(&format!("{}._irohv1._udp.local.", label(peer)));
    let srv = RData::SRV(SRV::new(0, 0, 4009, name("some-phone.local.")));
    let a = RData::A(A::new(192, 0, 2, 9));
    let records = [
        Record::from_rdata(instance, 120, srv),
        Record::from_rdata(name("some-phone.local."), 120, a),
    ];
    let search = async {
        loop {
            for record in &records {
                let mut m = Message::new(0, MessageType::Response, OpCode::Query);
                m.add_answer(record.clone());
                daemon.send_to(&m.to_vec().unwrap(), GROUP).unwrap();
            }
            let again = tokio::time::timeout(Duration::from_millis(200), found.recv());
            if let Ok(Some(addrs)) = again.await {
                return addrs;
            }
        }
    };
    let addrs = tokio::time::timeout(Duration::from_secs(10), search)
        .await
        .expect("not heard");
    assert_eq!(addrs, [SocketAddr::from(([192, 0, 2, 9], 4009))].into());
    assert!(ear.alive());
}

/// Apple resolves a service only with a TXT record (RFC 6763 §6.1); the port tells which address it goes with.
#[tokio::test(flavor = "multi_thread")]
async fn our_announcement_has_a_txt_record_also_after_a_change() {
    let me = SecretKey::generate().public();
    let listener = daemon();
    listener.set_nonblocking(true).unwrap();
    let listener = tokio::net::UdpSocket::from_std(listener).unwrap();
    let lan = Lan::new(me);
    let wanted = format!("{}._irohv1._udp.local.", label(me));
    let wanted = Name::from_str(&wanted).unwrap();
    for port in [4011, 4012] {
        let addr = TransportAddr::Ip(([192, 0, 2, 11], port).into());
        lan.publish(&[addr].into_iter().collect::<EndpointData>());
        let announced = async {
            let mut buf = [0; 9000];
            loop {
                let (n, _) = listener.recv_from(&mut buf).await.unwrap();
                let Ok(m) = Message::from_vec(&buf[..n]) else {
                    continue;
                };
                let ours = |r: &&Record| r.name == wanted;
                let new = m
                    .answers
                    .iter()
                    .filter(ours)
                    .any(|r| matches!(&r.data, RData::SRV(s) if s.port == port));
                let txt = m.answers.iter().filter(ours).any(|r| {
                    matches!(&r.data, RData::TXT(t) if t.txt_data.iter().any(|d| &**d == b"v=1"))
                });
                if new && txt {
                    return;
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(40), announced)
            .await
            .expect("no announcement with SRV and TXT");
    }
}

#[test]
fn ipv6_is_heard_only_from_the_link_and_from_port_5353() {
    let me = SecretKey::generate().public();
    let peer = label(SecretKey::generate().public());
    let instance = Name::from_str(&format!("{peer}._irohv1._udp.local.")).unwrap();
    let host = Name::from_str("h.local.").unwrap();
    let mut m = Message::new(0, MessageType::Response, OpCode::Query);
    let srv = RData::SRV(SRV::new(0, 0, 1, host.clone()));
    m.add_answer(Record::from_rdata(instance, 120, srv));
    m.add_answer(Record::from_rdata(
        host,
        120,
        RData::A(A::new(192, 0, 2, 1)),
    ));
    let bytes = m.to_vec().unwrap();
    let heard = |from: &str| {
        let mut records = Records::new(&label(me));
        take(&mut records, &bytes, from.parse().unwrap()).len()
    };
    assert_eq!(heard("[fe80::1]:5353"), 1);
    assert_eq!(heard("10.0.0.1:5353"), 1);
    assert_eq!(heard("[2001:db8::1]:5353"), 0);
    assert_eq!(heard("[fd00::1]:5353"), 0);
    assert_eq!(heard("10.0.0.1:40000"), 0);
}

#[test]
fn the_peers_table_takes_only_the_paired() {
    let (friend, other) = (
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    );
    let allow = Allow(Arc::new(move |id: &iroh::EndpointId| *id == friend));
    let shared = Shared::only(SecretKey::generate().public(), allow);
    let addr = [("192.0.2.1".parse().unwrap(), 1)];
    shared.heard(&label(friend), &addr);
    shared.heard(&label(other), &addr);
    assert_eq!(shared.peers().known.keys().collect::<Vec<_>>(), [&friend]);
}

#[test]
fn the_library_list_is_counted() {
    let mut listed = Listed::default();
    assert!((0..256).all(|n| listed.note(&n.to_string(), true)));
    assert!(listed.note("7", true), "known already");
    assert!(!listed.note("new", true));
    listed.note("7", false);
    assert!(listed.note("new", true));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_ear_the_library_list_feeds_the_peers() {
    let (a, b) = (
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    );
    let shared = Arc::new(Shared::new(a));
    let _running = start(&shared, &[], &crate::peers::Addrs::new(), None).unwrap();
    let other = Lan::new(b);
    let addr = TransportAddr::Ip(([192, 0, 2, 21], 4021).into());
    other.publish(&[addr].into_iter().collect::<EndpointData>());
    let mut found = shared.resolve(b);
    let addrs = tokio::time::timeout(Duration::from_secs(20), found.recv())
        .await
        .expect("not found");
    assert!(addrs.is_some());
}

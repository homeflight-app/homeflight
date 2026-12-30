use iroh::address_lookup::{AddressLookup, EndpointData};
use iroh::{EndpointId, SecretKey, TransportAddr};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use tokio::time::{Instant as Clock, timeout, timeout_at};

use super::super::records::Records;
use super::super::{Lan, choose};
use super::*;

fn label(id: EndpointId) -> String {
    let label = data_encoding::BASE32_NOPAD.encode(id.as_bytes());
    label.to_ascii_lowercase()
}

fn asked(id: u16) -> Vec<u8> {
    let mut message = Message::from_vec(&hello().unwrap()).unwrap();
    message.metadata.id = id;
    message.to_vec().unwrap()
}

const LINK: Link = Link {
    addr: Ipv4Addr::new(192, 168, 1, 2),
    prefix: 24,
};

/// Our answers, at 192.168.1.2:4001 and at addresses of other networks.
fn ours() -> (Answers, Shared) {
    let me = SecretKey::generate().public();
    let shared = Shared::new(me);
    let own = ["192.168.1.2:4001", "10.8.0.2:4001", "[fd00::2]:4001"];
    *shared.own.lock().unwrap() = own.iter().map(|a| a.parse().unwrap()).collect();
    (Answers::new(label(me), vec![LINK]), shared)
}

#[test]
fn one_answer_says_all_and_only_what_that_link_needs() {
    let (mut answers, shared) = ours();
    let from = "192.168.1.9:40000".parse().unwrap();
    let packet = answers.to(&asked(7), from, &shared, Instant::now());
    let packet = packet.unwrap();
    assert!(packet.len() < 300, "{} bytes", packet.len());
    let message = Message::from_vec(&packet).unwrap();
    assert_eq!(message.metadata.id, 7);
    assert_eq!(
        message.queries,
        Message::from_vec(&asked(7)).unwrap().queries
    );
    let mut said = message.answers.iter().chain(&message.additionals);
    assert!(said.all(|r| r.ttl <= 10 && r.dns_class == DNSClass::IN));
    let mut records = Records::new("somebody else");
    let heard = records.take(&packet, Instant::now());
    let addr = ("192.168.1.2".parse().unwrap(), 4001);
    assert_eq!(heard, [(label(shared.me), vec![addr])]);
}

#[test]
fn it_answers_only_the_link_and_not_often() {
    let (mut answers, shared) = ours();
    let now = Instant::now();
    let mut to = |packet: &[u8], from: &str, now| {
        let answer = answers.to(packet, from.parse().unwrap(), &shared, now);
        answer.is_some()
    };
    for from in ["192.168.2.9:40000", "8.8.8.8:40000", "[fe80::1]:40000"] {
        assert!(!to(&asked(1), from, now), "{from} is not on the link");
    }
    assert!(!to(&asked(1), "192.168.1.9:5353", now), "swarm-discovery's");
    let mut other = Message::from_vec(&asked(1)).unwrap();
    other.queries[0].set_name(Name::from_str("_http._tcp.local.").unwrap());
    let mut response = Message::from_vec(&asked(1)).unwrap();
    response.metadata.message_type = MessageType::Response;
    for bad in [
        &other.to_vec().unwrap()[..],
        &response.to_vec().unwrap(),
        b"",
        &[0; 12],
        &[0xff; 99],
    ] {
        assert!(!to(bad, "192.168.1.9:40000", now));
    }
    assert!(to(&asked(1), "192.168.1.9:40000", now));
    assert!(!to(&asked(2), "192.168.1.9:40000", now + PAUSE / 2));
    assert!(to(&asked(3), "192.168.1.9:40000", now + PAUSE));
    let later = now + PAUSE * 3;
    let ports = 50_000..50_100;
    let answered = ports.filter(|port| to(&asked(1), &format!("192.168.1.9:{port}"), later));
    assert_eq!(answered.count(), ASKERS);
}

#[test]
fn a_link_has_its_own_network() {
    let has = |prefix, ip: &str| Link { prefix, ..LINK }.has(ip.parse().unwrap());
    assert!(has(24, "192.168.1.255") && !has(24, "192.168.2.1"));
    assert!(has(0, "8.8.8.8") && has(32, "192.168.1.2") && !has(32, "192.168.1.3"));
}

/// On this machine's network: ours answers at once and to the asker, and a peer that only answers to the
/// group, as those before this did, changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn ours_answers_beside_one_that_does_not() {
    let Some(link) = choose(&netdev::get_interfaces()).links().first().copied() else {
        return;
    };
    let (new, old) = (
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    );
    let data = |port: u16| {
        let addr = TransportAddr::Ip((link.addr, port).into());
        [addr].into_iter().collect::<EndpointData>()
    };
    let (lan, library) = (
        Lan::new(new),
        MdnsAddressLookup::builder().build(old).unwrap(),
    );
    lan.publish(&data(4001));
    library.publish(&data(4002));
    sleep(Duration::from_secs(2)).await;
    let socket = UdpSocket::bind((link.addr, 0)).await.unwrap();
    SockRef::from(&socket)
        .set_multicast_if_v4(&link.addr)
        .unwrap();
    socket.send_to(&asked(9), (GROUP_V4, PORT)).await.unwrap();
    let until = Clock::now() + Duration::from_secs(1);
    let (mut buf, mut of_new) = (vec![0; PACKET], 0);
    while let Ok(got) = timeout_at(until, socket.recv_from(&mut buf)).await {
        let (n, from) = got.unwrap();
        assert_eq!(from.port(), PORT);
        let heard = Records::new("me").take(&buf[..n], Instant::now());
        assert!(heard.iter().all(|(who, _)| *who != label(old)));
        of_new += heard.iter().filter(|(who, _)| *who == label(new)).count();
    }
    assert_eq!(of_new, 1);
    // Both are found all the same.
    let third = Lan::new(SecretKey::generate().public());
    for (peer, port) in [(new, 4001), (old, 4002)] {
        let mut found = third.shared.resolve(peer);
        let found = timeout(Duration::from_secs(10), found.recv()).await;
        assert_eq!(found.unwrap().unwrap(), [(link.addr, port).into()].into());
    }
}

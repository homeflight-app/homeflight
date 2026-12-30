use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use iroh::address_lookup::AddressLookup;
use iroh::endpoint::presets::Minimal;
use iroh::{Endpoint, SecretKey, TransportAddr};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use n0_future::StreamExt;
use netdev::interface::flags::{IFF_LOOPBACK, IFF_MULTICAST, IFF_UP};

use super::*;

#[cfg(target_os = "linux")]
#[allow(clippy::panic)]
mod netns;

fn id(n: u8) -> EndpointId {
    SecretKey::from_bytes(&[n; 32]).public()
}

fn sock(s: &str) -> SocketAddr {
    s.parse().unwrap()
}

// netdev types its flags as the system does.
#[cfg(windows)]
type Flag = u32;
#[cfg(not(windows))]
type Flag = i32;

fn iface(index: u32, flags: &[Flag], v4: &[&str], v6: &[&str]) -> netdev::Interface {
    let mut i = netdev::Interface::dummy();
    i.index = index;
    i.flags = flags.iter().fold(0, |all, &f| {
        all | u32::try_from(i64::from(f)).unwrap_or_default()
    });
    i.ipv4 = v4.iter().map(|a| a.parse().unwrap()).collect();
    i.ipv6 = v6.iter().map(|a| a.parse().unwrap()).collect();
    i
}

const LAN: &[Flag] = &[IFF_UP, IFF_MULTICAST];

#[test]
fn chooses_every_up_multicast_interface_but_loopback() {
    let mut vpn = iface(5, &[IFF_UP], &["10.9.0.1/24"], &[]);
    vpn.default = true;
    let net = choose(&[
        iface(
            1,
            &[IFF_UP, IFF_LOOPBACK, IFF_MULTICAST],
            &["127.0.0.1/8"],
            &["::1/128"],
        ),
        iface(
            2,
            LAN,
            &["192.168.1.2/24", "192.168.7.2/24"],
            &["fe80::2/64"],
        ),
        iface(3, &[IFF_MULTICAST], &["192.168.3.2/24"], &[]),
        iface(4, LAN, &["10.1.0.2/24"], &[]),
        vpn,
        iface(6, LAN, &[], &["fe80::6/64"]),
    ]);
    let v4: Vec<String> = net.addrs_v4().iter().map(ToString::to_string).collect();
    assert_eq!(v4, ["10.1.0.2", "192.168.1.2", "192.168.7.2"]);
    assert_eq!(net.v6, BTreeSet::from([2, 6]));
    assert_eq!(
        net.default,
        Some(5),
        "a default route we cannot use still counts"
    );
}

#[test]
fn a_new_ipv6_address_alone_changes_nothing() {
    let before = choose(&[iface(2, LAN, &[], &["fe80::2/64"])]);
    let after = choose(&[iface(2, LAN, &[], &["fe80::2/64", "fd00::9/64"])]);
    assert_eq!(before, after);
}

type Log = Rc<RefCell<Vec<String>>>;

struct Fake {
    log: Log,
    alive: Rc<RefCell<bool>>,
}

impl Running for Fake {
    fn alive(&self) -> bool {
        *self.alive.borrow()
    }

    fn announce(&self, addrs: &BTreeSet<SocketAddr>) {
        self.log.borrow_mut().push(format!("announce {addrs:?}"));
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.log.borrow_mut().push("stop".into());
    }
}

#[test]
fn restarts_only_when_needed_and_retries_a_failed_start() {
    let log = Log::default();
    let alive = Rc::new(RefCell::new(true));
    let mut sup = Supervisor::<Fake>::default();
    let mut look = |net: &Net, addr: &str, stale: bool, works: bool| {
        let addrs = BTreeSet::from([sock(addr)]);
        sup.look(net.clone(), addrs, stale, |v4, _| {
            log.borrow_mut().push(format!("start {v4:?}"));
            works.then(|| Fake {
                log: log.clone(),
                alive: alive.clone(),
            })
        });
        log.borrow_mut().drain(..).collect::<Vec<_>>()
    };
    let none = Net::default();
    let wifi = choose(&[iface(2, LAN, &["192.168.1.2/24"], &[])]);
    // Nothing to join yet: still running, and a failed start is tried again.
    assert_eq!(look(&none, "1.1.1.1:1", false, false), ["start []"]);
    assert_eq!(look(&none, "1.1.1.1:1", false, true), ["start []"]);
    assert!(look(&none, "1.1.1.1:1", false, true).is_empty());
    let restart = ["stop", "start [192.168.1.2]"];
    assert_eq!(look(&wifi, "1.1.1.1:1", false, true), restart);
    assert_eq!(
        look(&wifi, "1.1.1.1:2", false, true),
        ["announce {1.1.1.1:2}"]
    );
    assert_eq!(look(&wifi, "1.1.1.1:2", true, true), restart);
    *alive.borrow_mut() = false;
    assert_eq!(look(&wifi, "1.1.1.1:2", false, true), restart);
}

fn heard(shared: &Shared, peer: EndpointId, addrs: &[&str]) {
    let text = data_encoding::BASE32_NOPAD
        .encode(peer.as_bytes())
        .to_ascii_lowercase();
    let addrs: Vec<_> = addrs
        .iter()
        .map(|a| sock(a))
        .map(|a| (a.ip(), a.port()))
        .collect();
    shared.heard(&text, &addrs);
}

#[test]
fn what_peers_send_is_checked_and_bounded() {
    let shared = Shared::new(id(0));
    let count = || shared.peers().known.len();
    shared.heard("not an id", &[("10.0.0.1".parse().unwrap(), 1)]);
    heard(&shared, id(0), &["10.0.0.1:1"]);
    heard(&shared, id(1), &["0.0.0.0:1", "224.0.0.1:1", "10.0.0.1:0"]);
    assert_eq!(count(), 0);
    let many: Vec<String> = (1..=40).map(|n| format!("10.0.0.{n}:1")).collect();
    heard(
        &shared,
        id(1),
        &many.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    assert_eq!(shared.peers().known[&id(1)].len(), MAX_ADDRS);
    heard(&shared, id(1), &[]);
    assert_eq!(count(), 0, "an expired peer is forgotten");
    let flood = |n: u16| {
        let mut seed = [9; 32];
        seed[..2].copy_from_slice(&n.to_le_bytes());
        SecretKey::from_bytes(&seed).public()
    };
    for n in 0..u16::try_from(MAX_PEERS).unwrap() {
        heard(&shared, flood(n), &["10.0.0.1:1"]);
    }
    assert!(!shared.peers().crowded);
    heard(&shared, id(2), &["10.0.0.2:1"]);
    assert!(shared.peers().crowded);
    assert_eq!(count(), MAX_PEERS);
    // A peer someone is asking for gets in all the same.
    let _asking = shared.resolve(id(3));
    heard(&shared, id(3), &["10.0.0.3:1"]);
    assert!(shared.peers().known.contains_key(&id(3)));
    assert_eq!(count(), MAX_PEERS);
}

#[test]
fn announces_every_ip_address_and_never_the_relay() {
    let ips = [
        "8.8.8.8:1",
        "100.64.0.2:1",
        "192.168.1.2:1",
        "[2001:4860::8888]:1",
        "[fd00::2]:1",
    ]
    .map(sock);
    let relay = TransportAddr::Relay("https://relay.example.org".parse().unwrap());
    let all = std::iter::once(relay).chain(ips.map(TransportAddr::Ip));
    assert_eq!(announced(&all.collect::<EndpointData>()), ips.into());
}

/// The first address record `lookup` gives for `peer`.
async fn find(lookup: &impl AddressLookup, peer: EndpointId) -> EndpointData {
    let search = async {
        loop {
            let mut items = lookup.resolve(peer).unwrap();
            if let Some(Ok(item)) = items.next().await {
                return item.endpoint_info().data.clone();
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), search)
        .await
        .expect("peer not found")
}

#[tokio::test(flavor = "multi_thread")]
async fn finds_and_is_found_by_the_library_lookup() {
    let (a, b) = (
        SecretKey::generate().public(),
        SecretKey::generate().public(),
    );
    let ours = Lan::new(a);
    let library = MdnsAddressLookup::builder().build(b).unwrap();
    let relay = TransportAddr::Relay("https://relay.example.org".parse().unwrap());
    let data = |port: u16| {
        let ips = [format!("192.0.2.7:{port}"), format!("[fd00::7]:{port}")];
        std::iter::once(relay.clone())
            .chain(ips.map(|a| TransportAddr::Ip(sock(&a))))
            .collect::<EndpointData>()
    };
    ours.publish(&data(4001));
    library.publish(&data(4002));
    for (found, port) in [
        (find(&library, a).await, 4001),
        (find(&ours, b).await, 4002),
    ] {
        assert_eq!(announced(&found), announced(&data(port)));
        assert_eq!(found.relay_urls().count(), 0, "no relay, sent or taken");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_dropped_endpoint_takes_the_lookup_with_it() {
    let endpoint = Endpoint::bind(Minimal).await.unwrap();
    let lan = Lan::new(endpoint.id());
    let state = Arc::downgrade(&lan.shared);
    endpoint.address_lookup().unwrap().add(lan);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(state.upgrade().is_some());
    drop(endpoint);
    let gone = async {
        while state.upgrade().is_some() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), gone)
        .await
        .expect("the lookup outlived its endpoint");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_running_discovery_says_it_is_alive() {
    // Or it would be started again at every look.
    let shared = Arc::new(Shared::new(id(0)));
    let running = discover(&shared, &[], &Addrs::new()).unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(running.alive());
}

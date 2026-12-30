//! Changing networks, for real: peer `a` (who searches) and peer `b` (who is searched) in two network
//! namespaces joined by veth pairs. Needs unprivileged user namespaces and `ip`; says SKIPPED without them.
//! `HF_LAN_LIBRARY=1` runs the same with the lookup of `iroh-mdns-address-lookup`, to show what it misses.

// The print macros are captured by the test harness, and a skip must be seen.
#![allow(clippy::explicit_write)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use iroh::address_lookup::AddressLookup;
use iroh::{SecretKey, TransportAddr};
use iroh_mdns_address_lookup::MdnsAddressLookup;
use n0_future::StreamExt;

use super::*;

const ROLE: &str = "HF_NETNS_ROLE";

fn key(n: u8) -> EndpointId {
    SecretKey::from_bytes(&[n; 32]).public()
}

fn lookup(n: u8) -> Box<dyn AddressLookup> {
    if std::env::var_os("HF_LAN_LIBRARY").is_some() {
        Box::new(MdnsAddressLookup::builder().build(key(n)).unwrap())
    } else {
        Box::new(Lan::new(key(n)))
    }
}

fn say(text: &str) {
    writeln!(std::io::stderr(), "{text}").unwrap();
}

fn ip(args: &str) {
    let status = Command::new("ip").args(args.split(' ')).status().unwrap();
    assert!(status.success(), "ip {args}");
}

/// Runs this same test again, alone, as `role` in a namespace made by `unshare <flags>`.
fn again(flags: &str, test: &str, role: &str) -> Command {
    let mut c = Command::new("unshare");
    c.arg(flags)
        .arg(std::env::current_exe().unwrap())
        .args([
            &format!("lan::tests::netns::{test}"),
            "--exact",
            "--nocapture",
        ])
        .env(ROLE, role);
    c
}

/// Peer `b`: does what peer `a` writes to it.
struct Peer {
    child: Child,
    to: ChildStdin,
    from: BufReader<ChildStdout>,
}

impl Peer {
    fn start(test: &str) -> Self {
        let mut child = again("-n", test, "b")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let (to, from) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
        let mut peer = Peer {
            child,
            to,
            from: BufReader::new(from),
        };
        peer.wait_ack();
        peer
    }

    fn wait_ack(&mut self) {
        let mut line = String::new();
        while !line.contains("ACK") {
            line.clear();
            assert!(self.from.read_line(&mut line).unwrap() > 0, "peer b died");
        }
    }

    fn tell(&mut self, command: &str) {
        writeln!(self.to, "{command}").unwrap();
        self.wait_ack();
    }

    /// Joins the two namespaces with a new pair `va<n>`/`vb<n>` on `10.<n>.0.0/24` and tells `b` to announce.
    fn link(&mut self, n: u8, default_a: bool) {
        ip(&format!("link add va{n} type veth peer name vb{n}"));
        ip(&format!("link set vb{n} netns {}", self.child.id()));
        ip(&format!("addr add 10.{n}.0.1/24 dev va{n}"));
        ip(&format!("link set va{n} up"));
        if default_a {
            ip(&format!("route add default dev va{n}"));
        }
        self.tell(&format!("ip addr add 10.{n}.0.2/24 dev vb{n}"));
        self.tell(&format!("ip link set vb{n} up"));
        self.tell(&format!("ip route add default dev vb{n}"));
        self.tell(&format!("publish 10.{n}.0.2:4000"));
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn run_b() {
    // Made once there is a network, so that only `a` is ever without one.
    let mut lan = None;
    let ack = || writeln!(std::io::stdout(), "ACK").unwrap();
    ack();
    for line in std::io::stdin().lock().lines() {
        let line = line.unwrap();
        if let Some(args) = line.strip_prefix("ip ") {
            ip(args);
        } else if let Some(addr) = line.strip_prefix("publish ") {
            let addr = TransportAddr::Ip(addr.parse().unwrap());
            let lan = lan.get_or_insert_with(|| lookup(2));
            lan.publish(&[addr].into_iter().collect::<EndpointData>());
        }
        ack();
    }
}

async fn finds(lan: &dyn AddressLookup, addr: &str) {
    let want: SocketAddr = addr.parse().unwrap();
    let search = async {
        loop {
            let mut items = lan.resolve(key(2)).unwrap();
            while let Some(Ok(item)) = items.next().await {
                if item.endpoint_info().data.ip_addrs().any(|a| *a == want) {
                    return;
                }
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(45), search)
        .await
        .unwrap_or_else(|_| panic!("NOT FOUND: {addr}"));
    say(&format!("found {addr}"));
}

/// Why this machine cannot run the scenarios, if it cannot.
fn cannot() -> Option<&'static str> {
    let runs = |program: &str, args: &[&str]| {
        let out = Command::new(program).args(args).output();
        out.is_ok_and(|o| o.status.success())
    };
    let needs =
        "ip link add va0 type veth peer name vb0 && ip link add vpn0 type dummy && unshare -n true";
    if !runs("unshare", &["-rn", "true"]) {
        Some("cannot make a network namespace (unshare -rn)")
    } else if !runs("ip", &["-V"]) {
        Some("no `ip` command")
    } else if !runs("unshare", &["-rn", "sh", "-c", needs]) {
        Some("no veth, dummy or nested namespace inside a namespace")
    } else {
        None
    }
}

/// True in the process that has to run the scenario, as `a`.
fn is_a(test: &str) -> bool {
    match std::env::var(ROLE).as_deref() {
        Ok("a") => return true,
        Ok(_) => run_b(),
        Err(_) => match cannot() {
            None => {
                let status = again("-rn", test, "a").status().unwrap();
                assert!(status.success(), "{test} failed in its namespace");
            }
            Some(why) => say(&format!("\nSKIPPED {test}: {why}. NOT TESTED.")),
        },
    }
    false
}

#[tokio::test(flavor = "multi_thread")]
async fn network_that_comes_later() {
    if !is_a("network_that_comes_later") {
        return;
    }
    let lan = lookup(1);
    let mut b = Peer::start("network_that_comes_later");
    tokio::time::sleep(Duration::from_secs(2)).await;
    b.link(1, true);
    finds(lan.as_ref(), "10.1.0.2:4000").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn default_route_without_the_peer() {
    if !is_a("default_route_without_the_peer") {
        return;
    }
    // Like a VPN: it holds the default route and cannot do multicast.
    ip("link add vpn0 type dummy");
    ip("addr add 10.9.0.1/24 dev vpn0");
    ip("link set vpn0 up");
    ip("route add default dev vpn0");
    let mut b = Peer::start("default_route_without_the_peer");
    b.link(1, false);
    let lan = lookup(1);
    finds(lan.as_ref(), "10.1.0.2:4000").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn interface_goes_and_another_comes() {
    if !is_a("interface_goes_and_another_comes") {
        return;
    }
    let mut b = Peer::start("interface_goes_and_another_comes");
    b.link(1, true);
    let lan = lookup(1);
    finds(lan.as_ref(), "10.1.0.2:4000").await;
    ip("link del va1");
    b.link(2, true);
    finds(lan.as_ref(), "10.2.0.2:4000").await;
}

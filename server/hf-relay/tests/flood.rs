//! Memory under a flood of registrations and live connections. Alone in its process so the
//! resident size is this test's.
#![cfg(target_os = "linux")] // It reads /proc/self.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{Device, config, start};
use hf_crypto::ids;
use hf_crypto::keys::MailboxKey;
use hf_proto::Error;
use hf_proto::relay::Registration;
use hf_relay::state::{Clock, State};

fn rss_kib() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    let line = status.lines().find(|l| l.starts_with("VmRSS:")).unwrap();
    line.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[test]
fn a_flood_of_mailboxes_with_full_token_sets_stops_at_the_token_budget() {
    let (clock, _) = Clock::manual(common::START);
    let c = config();
    let budget = c.limits.max_token_hashes;
    let s = State::new(c, clock).unwrap();
    let before = rss_kib();
    let (mut kept, mut refused, mut held) = (0usize, 0usize, Vec::new());
    for i in 0..20_000u32 {
        let mut key = [0u8; 32];
        key[..4].copy_from_slice(&i.to_be_bytes());
        let id = ids::mailbox_id(&key);
        s.register(id, key).unwrap();
        let tokens: Vec<[u8; 32]> = (0..4096u32)
            .map(|t| *blake3::hash(&[i.to_be_bytes(), t.to_be_bytes()].concat()).as_bytes())
            .collect();
        match s.attach(&id, &tokens) {
            Ok(a) => {
                kept += 1;
                held.push(a);
            }
            Err(e) => {
                assert_eq!(e, Error::RateLimited);
                refused += 1;
            }
        }
    }
    let delta = rss_kib() - before;
    eprintln!(
        "tokens: {kept} full mailboxes kept, {refused} refused, total {}, rss +{delta} KiB",
        s.token_total()
    );
    assert!(s.token_total() <= budget);
    assert!(delta < 250 * 1024, "{delta} KiB");
}

#[tokio::test]
async fn live_connections_cost_a_bounded_amount_each() {
    let mut c = config();
    c.limits.connections_per_ip = 10_000;
    c.limits.ip_per_second = 10_000;
    c.limits.registrations_per_ip_hour = 10_000;
    let server = start(c.clone()).await;
    let before = rss_kib();
    let mut devices = Vec::new();
    for i in 0..300u32 {
        let mut seed = [0u8; 32];
        seed[..4].copy_from_slice(&i.to_be_bytes());
        let mut d = Device::connect(&server, MailboxKey::from_seed(&seed)).await;
        let solution = d.solve(&c);
        d.send_hello(d.hello(Some(Registration::Pow(solution))))
            .await;
        assert!(d.recv().await.is_some());
        devices.push(d);
    }
    let delta = rss_kib() - before;
    eprintln!(
        "live: 300 registered connections (relay and test clients together) rss +{delta} KiB"
    );
    assert!(delta < 300 * 1024);
    assert_eq!(devices.len(), 300);
}

//! Two paired homes with no relay of any kind and no multicast, as iPhones: each is told where the other is.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::path::Path;
use std::time::{Duration, Instant};

use common::{CHILD, Steps, delivered, options, paired_cores, run_child, send, until};
use hf_core::api::{Core, Event, LanAnnouncement};

/// Opens `home` again, waiting at most 10 s for the old core's tasks to free its lock.
async fn reopen(home: &Path) -> (Core, Steps) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (options, steps) = options(home);
        match Core::open(options) {
            Ok(core) => return (core, steps),
            Err(error) if Instant::now() >= deadline => panic!("{error}"),
            Err(_) => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// What `core` announces once it is bound, which it says with an event.
async fn announced(core: &Core, steps: &mut Steps) -> LanAnnouncement {
    loop {
        if let Some(announcement) = core.lan_announcement() {
            return announcement;
        }
        while !matches!(steps.event().await, Event::Device) {}
    }
}

fn at(announcement: &LanAnnouncement) -> Vec<String> {
    vec![format!("127.0.0.1:{}", announcement.port)]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_arrives_between_two_homes_told_of_each_other() {
    let name = "a_file_arrives_between_two_homes_told_of_each_other";
    if std::env::var_os(CHILD).is_none() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "told")]);
    }
    let (a, b, mut relay) = paired_cores().await;
    relay.server.stop();
    drop((a, b));
    let (a, mut a_steps) = reopen(&relay.homes.path().join("a")).await;
    let (b, mut b_steps) = reopen(&relay.homes.path().join("b")).await;
    assert!(a.lan_announcement().is_none(), "nothing is bound yet");
    a.start().await;
    b.start().await;
    let of_a = announced(&a, &mut a_steps).await;
    let of_b = announced(&b, &mut b_steps).await;
    assert_eq!(of_a.service, "_irohv1._udp");
    assert_eq!(of_a.instance.len(), 52);
    assert_eq!(of_a.txt, ["v=1"]);
    a.lan_found(&of_b.instance, &at(&of_b));
    b.lan_found(&of_a.instance, &at(&of_a));
    let (id, _) = send(&relay, &a, "told.txt").await;
    until(&a, &id, delivered).await;
    let got = std::fs::read(relay.homes.path().join("b/inbox/told.txt")).unwrap();
    assert_eq!(got, b"told.txt");
    a.stop().await;
    assert!(a.lan_announcement().is_none());
    b.stop().await;
}

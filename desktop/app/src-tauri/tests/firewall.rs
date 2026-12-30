//! What the page is told of Windows' firewall, and when the engine may listen on the first run.
#![allow(clippy::unwrap_used)]

mod common;

use std::time::Duration;

use common::{device_at, relay_on};
use hf_core::api::RelayConfig;
use homeflight_lib::commands::pairing::PairStart;
use homeflight_lib::firewall::{DOMAIN, FirewallState, PRIVATE, PUBLIC, Rule, decide};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio::time::timeout;

const EXE: &str = r"C:\Users\Íñigo\AppData\Local\Homeflight\homeflight.exe";

/// A rule as Windows writes it when it asks.
fn rule(action: &str, active: &str, profile: &str) -> Rule {
    let app = EXE.to_lowercase();
    let value = format!(
        "v2.31|Action={action}|Active={active}|Dir=In|Protocol=6|{profile}App={app}|Name=homeflight.exe|Desc=homeflight.exe|Defer=User|"
    );
    Rule::parse(&value).unwrap()
}

#[test]
fn with_no_rule_of_ours_windows_has_not_asked() {
    let other = r"v2.31|Action=Block|Active=TRUE|Dir=In|App=C:\other\homeflight.exe|";
    let other = Rule::parse(other).unwrap();
    assert_eq!(decide(&[], EXE, PRIVATE), FirewallState::None);
    // Also when the network in use is not known.
    assert_eq!(decide(&[other], EXE, 0), FirewallState::None);
}

#[test]
fn a_block_of_the_network_in_use_blocks_also_beside_an_allow() {
    let block = rule("Block", "TRUE", "Profile=Private|");
    let allow = rule("Allow", "TRUE", "Profile=Private|");
    assert_eq!(
        decide(std::slice::from_ref(&block), EXE, PRIVATE),
        FirewallState::Blocked
    );
    let both = [allow.clone(), block];
    assert_eq!(decide(&both, EXE, PRIVATE), FirewallState::Blocked);
    assert_eq!(decide(&[allow], EXE, PRIVATE), FirewallState::Allowed);
}

#[test]
fn a_rule_of_another_network_or_turned_off_blocks_nothing() {
    let public = rule("Block", "TRUE", "Profile=Public|");
    let off = rule("Block", "FALSE", "Profile=Private|");
    let rules = [public, off];
    assert_eq!(decide(&rules, EXE, PRIVATE), FirewallState::Unknown);
    assert_eq!(decide(&rules, EXE, 0), FirewallState::Unknown);
    // Two networks at once.
    assert_eq!(
        decide(&rules, EXE, PRIVATE | PUBLIC),
        FirewallState::Blocked
    );
}

#[test]
fn a_rule_may_name_several_networks_or_none_which_is_all() {
    let two = rule("Block", "TRUE", "Profile=Domain|Profile=Private|");
    assert_eq!(
        decide(std::slice::from_ref(&two), EXE, DOMAIN),
        FirewallState::Blocked
    );
    assert_eq!(decide(&[two], EXE, PUBLIC), FirewallState::Unknown);
    let all = rule("Block", "TRUE", "");
    assert_eq!(decide(&[all], EXE, PUBLIC), FirewallState::Blocked);
}

#[test]
fn what_goes_out_and_what_names_no_program_are_no_rules_of_ours() {
    assert!(
        Rule::parse(&format!(
            "v2.31|Action=Block|Active=TRUE|Dir=Out|App={EXE}|"
        ))
        .is_none()
    );
    assert!(Rule::parse("v2.31|Action=Allow|Active=TRUE|Dir=In|LPort=5353|").is_none());
    assert!(Rule::parse("").is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_run_listens_once_a_device_is_being_added() {
    let homes = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut app = device_at(&homes, "a");
    app.relay = RelayConfig {
        url: relay_on(listener),
        dev: true,
        pin_cert: None,
        iroh_relay: None,
        iroh_pin_cert: None,
    };
    assert!(app.listens_later(FirewallState::None));
    // Nothing waits where nothing is asked: any other system says `Unknown`.
    for state in [
        FirewallState::Unknown,
        FirewallState::Allowed,
        FirewallState::Blocked,
    ] {
        assert!(!app.listens_later(state));
    }
    let short = Duration::from_millis(50);
    assert!(timeout(short, app.adding.notified()).await.is_err());
    let start = PairStart::InvitePerson {
        by: homeflight_lib::commands::pairing::By::Link,
        folder: None,
        name_hint: "Ana".to_owned(),
    };
    app.pair_start(start).await.unwrap();
    assert!(timeout(short, app.adding.notified()).await.is_ok());
    // With an invitation out there is somebody to hear.
    let out = async {
        while app.listens_later(FirewallState::None) {
            tokio::time::sleep(short).await;
        }
    };
    timeout(Duration::from_secs(20), out).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn while_the_engine_waits_it_is_not_said_that_its_relay_is_not_connected() {
    let homes = TempDir::new().unwrap();
    let app = device_at(&homes, "a");
    let said = || app.diagnostics().unwrap().relay_connected;
    let look = async {
        // With no relay there is nothing registered: that is told.
        while said() != Some(false) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let relay = relay_on(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let relay = serde_json::json!({ "url": relay, "dev": true });
        app.set_relay(serde_json::from_value(relay).unwrap())
            .await
            .unwrap();
        assert_eq!(said(), None);
        app.adding.notify_one();
        while said() != Some(true) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        app.close().await;
    };
    let look = timeout(Duration::from_secs(20), look);
    tokio::select! {
        done = look => done.unwrap(),
        () = app.run(true, std::future::pending()) => unreachable!("it follows for ever"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_state_that_cannot_be_read_does_not_say_that_nobody_is_there() {
    let homes = TempDir::new().unwrap();
    let app = device_at(&homes, "a");
    assert!(app.listens_later(FirewallState::None));
    std::fs::write(homes.path().join("a/state.sealed"), b"no state").unwrap();
    assert!(!app.listens_later(FirewallState::None));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_folder_is_used_while_the_engine_waits_and_does_not_start_it() {
    let homes = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = device_at(&homes, "a");
    let relay = serde_json::json!({ "url": relay_on(listener), "dev": true });
    app.set_relay(serde_json::from_value(relay).unwrap())
        .await
        .unwrap();
    let photos = homes.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let follow = async {
        loop {
            app.settle().await;
            // The page's command wakes it; this one is only asked.
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let connected = || app.core().unwrap().diagnostics().relay_connected;
    let test = async {
        // A command that works with the engine makes the change wait: `follow` makes it.
        let held = app.held().await.unwrap();
        app.choose_inbox(Some(photos.clone())).await.unwrap();
        assert!(app.inbox().waits());
        drop(held);
        while app.inbox().waits() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(app.inbox().used, photos);
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(!connected(), "it does not listen yet");
        app.adding.notify_one();
        while !connected() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::select! {
        () = app.run(true, follow) => unreachable!("it runs with the app"),
        done = timeout(Duration::from_secs(20), test) => done.unwrap(),
    }
}

/// Another folder holds the engine for longer than a command waits, just when a device is being added.
#[tokio::test(flavor = "multi_thread")]
async fn an_engine_that_is_busy_when_it_may_listen_starts_later() {
    let homes = TempDir::new().unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let app = device_at(&homes, "a");
    let relay = serde_json::json!({ "url": relay_on(listener), "dev": true });
    app.set_relay(serde_json::from_value(relay).unwrap())
        .await
        .unwrap();
    let test = async {
        let busy = app.gate.write().await;
        app.adding.notify_one();
        tokio::time::sleep(Duration::from_secs(6)).await;
        drop(busy);
        while !app.core().unwrap().diagnostics().relay_connected {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::select! {
        () = app.run(true, std::future::pending()) => unreachable!("it runs with the app"),
        done = timeout(Duration::from_secs(20), test) => done.unwrap(),
    }
}

#[tokio::test]
async fn a_firewall_that_does_not_answer_is_unknown() {
    let (answer, never) = std::sync::mpsc::channel::<()>();
    let stalled = homeflight_lib::firewall::within(move || {
        let _ = never.recv();
        Some(FirewallState::None)
    });
    let state = timeout(Duration::from_secs(5), stalled).await;
    assert_eq!(state.unwrap(), FirewallState::Unknown);
    drop(answer);
}

#[cfg(not(windows))]
#[tokio::test]
async fn another_system_has_nothing_to_say() {
    let state = homeflight_lib::firewall::firewall_state().await;
    assert_eq!(state, FirewallState::Unknown);
}

#[cfg(windows)]
#[tokio::test]
async fn windows_lets_its_rules_be_read() {
    // The test program has no rule: nothing but `None` proves that the rules were read.
    let state = homeflight_lib::firewall::firewall_state().await;
    assert_eq!(state, FirewallState::None);
}

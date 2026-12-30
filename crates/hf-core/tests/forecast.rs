//! `Core::forecast`: what will happen, asked before sending.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs::File;
use std::time::{Duration, Instant};

use common::{paired_cores, state_of};
use hf_core::api::{Core, FileSource, Forecast};
use hf_core::error::Error;
use hf_delivery::{
    Block, PlanInput, Presence, Recipient, RelayCaps, SenderContext, SenderKind, TOO_BIG,
    TargetKind,
};

/// Asks until the first phrase is `key`: the connections of a `start` take a moment.
async fn until_says(core: &Core, key: &str) -> Forecast {
    let asked = async {
        loop {
            let forecast = core.forecast("b", 1000).await.unwrap();
            if forecast.phrases[0].key == key {
                return forecast;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let forecast = tokio::time::timeout(Duration::from_secs(20), asked).await;
    forecast.expect("the phrase within 20 s")
}

#[tokio::test(flavor = "multi_thread")]
async fn forecast_for_a_live_peer_says_now() {
    let (a, b, _relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    let forecast = until_says(&a, "plan.now").await;
    assert!(!forecast.blocked);
    assert_eq!(forecast.phrases.len(), 1);
    assert!(a.transfers().is_empty());
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forecast_asked_right_after_the_start_waits_for_the_connections() {
    let (a, b, _relay) = paired_cores().await;
    b.start().await;
    a.start().await;
    until_says(&a, "plan.now").await;
    for _ in 0..5 {
        a.stop().await;
        a.start().await;
        let forecast = a.forecast("b", 1000).await.unwrap();
        assert_eq!(forecast.phrases[0].key, "plan.now");
    }
    a.stop().await;
    b.stop().await;
}

/// Asked with no connections, and none to come.
#[tokio::test(flavor = "multi_thread")]
async fn many_forecasts_wait_together_and_hold_nothing() {
    let (a, _b, _relay) = paired_cores().await;
    let asked = Instant::now();
    let all = async {
        let all = (0..20).map(|_| a.forecast("b", 1000));
        (futures_util::future::join_all(all).await, asked.elapsed())
    };
    let other = async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        a.set_name("renamed").await.unwrap();
        asked.elapsed()
    };
    let ((all, took), other) = tokio::join!(all, other);
    // Against each other, not the clock: a busy machine makes both late. One after another they take a minute.
    assert!(other < took, "{other:?} {took:?}");
    assert!(took < Duration::from_secs(20), "{took:?}");
    for forecast in all {
        assert_ne!(forecast.unwrap().phrases[0].key, "plan.now");
    }
}

/// The input of a send to a desktop that is off.
fn off_pc() -> PlanInput {
    let now = hf_core::state::now();
    PlanInput {
        sender: SenderContext {
            kind: SenderKind::Desktop,
            now,
        },
        recipient: Recipient {
            kind: TargetKind::Desktop,
            person: false,
            background: false,
            wake: false,
            nse_budget: 0,
            name: "b".into(),
        },
        presence: Presence::Offline,
        wake_token_expires: None,
        guardians: Vec::new(),
        relay: RelayCaps {
            mailbox: false,
            mailbox_max: 0,
            quota_left: None,
            quota_resets: 0,
        },
        prekey_created: now,
        total_bytes: 1000,
        first_time_with_person: false,
        direct_likely: Some(true),
        revoked: false,
        kind_supported: true,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn forecast_for_an_off_pc_is_not_now() {
    let (a, _b, _relay) = paired_cores().await;
    a.start().await;
    let input = off_pc();
    let wanted = hf_delivery::forecast(&hf_delivery::plan::plan(&input), &input);
    assert_ne!(wanted[0].key, "plan.now");
    let forecast = until_says(&a, wanted[0].key).await;
    assert!(!forecast.blocked);
    a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn forecast_without_a_relay_answer_is_never_now() {
    let (a, b, mut relay) = paired_cores().await;
    a.start().await;
    b.start().await;
    until_says(&a, "plan.now").await;
    relay.server.stop();
    let asked = Instant::now();
    let forecast = a.forecast("b", 1000).await.unwrap();
    assert!(asked.elapsed() < Duration::from_secs(4));
    assert_ne!(forecast.phrases[0].key, "plan.now");
    a.stop().await;
    b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn forecast_of_a_too_big_send_is_blocked() {
    let (a, _b, relay) = paired_cores().await;
    a.start().await;
    let forecast = a.forecast("b", TOO_BIG + 1).await.unwrap();
    assert!(forecast.blocked);
    assert_eq!(forecast.phrases[0].key, "plan.too_big");
    // And the send itself is refused: a sparse file, which takes no room.
    let path = relay.homes.path().join("huge");
    let file = File::create(&path).unwrap();
    // NTFS gives the whole length room on the disk unless the file is marked sparse first.
    #[cfg(windows)]
    assert!(
        std::process::Command::new("fsutil")
            .args(["sparse", "setflag"])
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    file.set_len(TOO_BIG + 1).unwrap();
    let sent = a.send_files("b", vec![FileSource::Path(path)]).await;
    if let Ok(id) = &sent {
        panic!("sent: {:?}", state_of(&a, id));
    }
    assert!(
        matches!(sent, Err(Error::Blocked(Block::TooBig))),
        "{sent:?}"
    );
    assert!(a.transfers().is_empty());
    a.stop().await;
}

//! Two taps, the last resort of an iPhone sender.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::push::{Asleep, peer};
use common::{delivered, state_of, until};
use hf_core::api::{FileSource, Platform, PushShown};
use hf_delivery::{SendState, WaitReason};

/// More than an iPhone's notification extension downloads by itself.
const LARGE: u64 = 9 << 20;

/// The PC sends the phone a file of [`LARGE`] bytes: the send's id.
async fn send_large(pair: &Asleep) -> String {
    let file = pair.homes.path().join("big");
    fs::write(&file, vec![7; 9 << 20]).unwrap();
    let to = peer(&pair.pc_home()).identity;
    let files = vec![FileSource::Path(file)];
    pair.pc.send_files(&to, files).await.unwrap()
}

const OPENS: SendState = SendState::Waiting(WaitReason::OpensApp);

/// Longer than the second a watch waits before it is posted, and than a look takes.
const LOOK: Duration = Duration::from_secs(20);

async fn iphones() -> Asleep {
    Asleep::between(2, Platform::Ios, Platform::Ios).await
}

#[tokio::test(flavor = "multi_thread")]
async fn two_taps_goes_wake_watch_needs_you_delivered() {
    let mut pair = iphones().await;
    let id = send_large(&pair).await;
    let notice = pair.push.wake().await.notice.unwrap();
    let shown = pair.phone.on_push(&notice).await;
    assert!(
        matches!(
            shown,
            PushShown::Notice {
                tap: true,
                fetch: false,
                ..
            }
        ),
        "the receiver is asked to tap"
    );
    until(&pair.pc, &id, |s| *s == OPENS).await;
    tokio::time::sleep(LOOK).await;
    // The sender's app is killed; the receiver taps and opens.
    pair.pc.stop().await;
    pair.phone.start().await;
    let watch = pair.push.wake().await.notice.unwrap();
    let shown = pair.pc.on_push(&watch).await;
    let expected = PushShown::Notice {
        from: peer(&pair.pc_home()).name,
        count: 1,
        bytes: LARGE,
        fetch: false,
        tap: true,
        mine: true,
        photos: false,
    };
    assert!(shown == expected);
    assert_eq!(state_of(&pair.pc, &id), SendState::NeedsYou);
    pair.pc.start().await;
    until(&pair.pc, &id, delivered).await;
}

/// Makes every round of `home` look `secs` older.
fn age(home: &Path, secs: u64) {
    let path = home.join("two_taps.json");
    let mut log: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for taps in log.as_object_mut().unwrap().values_mut() {
        taps["at"] = (taps["at"].as_u64().unwrap() - secs).into();
    }
    fs::write(&path, serde_json::to_vec(&log).unwrap()).unwrap();
}

/// Restarts the sender's service, which looks at the queue at once.
async fn look_again(pair: &Asleep) {
    pair.pc.stop().await;
    age(&pair.pc_home(), 601);
    pair.pc.start().await;
}

fn phrase(pair: &Asleep, id: &str) -> String {
    let sends = pair.pc.transfers();
    sends.into_iter().find(|t| t.id == id).unwrap().phrase.key
}

#[tokio::test(flavor = "multi_thread")]
async fn after_three_rounds_it_asks_both_to_open() {
    let mut pair = iphones().await;
    let id = send_large(&pair).await;
    pair.push.wake().await;
    for _ in [2, 3] {
        tokio::time::sleep(LOOK).await;
        look_again(&pair).await;
        pair.push.wake().await;
    }
    tokio::time::sleep(LOOK).await;
    assert_ne!(phrase(&pair, &id), "plan.both_open");
    look_again(&pair).await;
    let asked = async {
        while phrase(&pair, &id) != "plan.both_open" {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(40), asked).await;
    asked.expect("both are asked to open");
    assert_eq!(state_of(&pair.pc, &id), OPENS);
    assert!(pair.push.seen.try_recv().is_err(), "no fourth wake");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_taps_is_not_used_when_the_plan_has_another_route() {
    let mut pair = Asleep::between(2, Platform::Ios, Platform::Android).await;
    pair.send("file.txt").await;
    let notice = pair.push.wake().await.notice.unwrap();
    let shown = pair.phone.on_push(&notice).await;
    assert!(
        matches!(
            shown,
            PushShown::Notice {
                tap: false,
                fetch: true,
                ..
            }
        ),
        "an ordinary wake"
    );
    assert!(!pair.pc_home().join("two_taps.json").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_round_the_receiver_answered_serves_no_other_send() {
    let mut pair = iphones().await;
    let first = send_large(&pair).await;
    pair.push.wake().await;
    until(&pair.pc, &first, |s| *s == OPENS).await;
    pair.phone.start().await;
    // Nothing tells the sender that the phone is back so soon after its greeting: its queue looks within
    // 30 s. An object that stops on its way is given up by the receiver after 30 s more, and goes again.
    let arrived = async {
        while !delivered(&state_of(&pair.pc, &first)) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let arrived = tokio::time::timeout(Duration::from_mins(3), arrived).await;
    assert!(arrived.is_ok(), "stays {:?}", state_of(&pair.pc, &first));
    pair.phone.stop().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    // The watch on the phone may have rung the sender meanwhile.
    while pair.push.seen.try_recv().is_ok() {}
    send_large(&pair).await;
    let rung = async {
        loop {
            let notice = pair.push.wake().await.notice.unwrap();
            let shown = pair.phone.on_push(&notice).await;
            if matches!(shown, PushShown::Notice { mine: false, .. }) {
                break;
            }
        }
    };
    let rung = tokio::time::timeout(LOOK, rung).await;
    rung.expect("a round of its own");
}

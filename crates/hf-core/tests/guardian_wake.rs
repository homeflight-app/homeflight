//! A guardian wakes its user's sleeping phone for what it holds (wire.md §5.2, §8.8, §11.2).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::push::{Asleep, state};
use common::{delivered, until};
use hf_core::api::PushShown;
use hf_delivery::SendState;
use hf_proto::identity::card::SignedCard;

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_wakes_the_phone_once_and_it_gets_the_file() {
    let mut pair = Asleep::with_guardian(30).await;
    let (home, office) = (pair.pc_home(), pair.homes.path().join("office"));
    // Only the guardian can wake the phone.
    let forget = pair.pc.edit_state(|pc| {
        pc.devices[0].wake_tokens.clear();
        pc.devices[0].push_registration = None;
    });
    forget.await.unwrap();
    let phone = state(&home).devices[0].identity.clone();
    let ready = || {
        let card = hex::decode(&state(&home).devices[1].card).unwrap();
        let card = SignedCard::decode(&card).unwrap();
        let office = state(&office).devices;
        let known = office.iter().find(|d| d.identity == phone);
        card.unverified().guardian.is_some() && known.is_some_and(|d| !d.wake_tokens.is_empty())
    };
    let waited = async {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let waited = tokio::time::timeout(Duration::from_secs(45), waited).await;
    waited.expect("a guardian that can wake it within 45 s");

    let id = pair.send("file.txt").await;
    until(&pair.pc, &id, |s| matches!(s, SendState::HeldBy(_))).await;
    let rung = std::time::Instant::now();
    let notice = pair.push.wake().await.notice.unwrap();
    assert!(
        rung.elapsed() < Duration::from_secs(10),
        "{:?}",
        rung.elapsed()
    );
    let shown = pair.phone.on_push(&notice).await;
    let PushShown::Notice {
        from,
        fetch: true,
        mine: false,
        ..
    } = &shown
    else {
        panic!("{shown:?}");
    };
    assert_eq!(from, "", "it is not the guardian's");
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(pair.push.seen.try_recv().is_err(), "it rang twice");
    pair.phone.start().await;
    let got = pair.phone_steps.transfer().await;
    assert_eq!(got.names, ["file.txt"]);
    until(&pair.pc, &id, delivered).await;
}

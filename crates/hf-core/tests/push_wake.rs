//! A send to a sleeping phone wakes it and is delivered (wire §7.2 type 13, §8.8).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::fs;
use std::path::Path;
use std::time::Duration;

use common::push::{Asleep, peer, state};
use common::{CHILD, delivered, run_child, spools, state_of, until};
use hf_core::api::{FileSource, Platform, PushShown};
use hf_core::state::PairKind;
use hf_crypto::envelope::{Opener, TagKey};
use hf_delivery::{SendState, WaitReason};
use hf_proto::control::{Control, WakeNotice};
use hf_proto::envelope::header::Head;
use hf_proto::identity::card::SignedCard;
use hf_proto::push::PushOutcome;

const OPENS: SendState = SendState::Waiting(WaitReason::OpensApp);

#[tokio::test(flavor = "multi_thread")]
async fn an_asleep_phone_is_woken_and_gets_the_file() {
    let mut pair = Asleep::new(30).await;
    let id = pair.send("file.txt").await;
    pair.push.wake().await;
    until(&pair.pc, &id, |s| *s == SendState::Sending(0)).await;
    assert_eq!(spools(&pair.pc_home()), 1, "kept until the ack");
    pair.phone.start().await;
    let got = pair.phone_steps.transfer().await;
    assert_eq!(got.names, ["file.txt"]);
    until(&pair.pc, &id, delivered).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_token_is_skipped() {
    let mut pair = Asleep::new(30).await;
    pair.push
        .outcomes
        .lock()
        .unwrap()
        .push_back(PushOutcome::Expired);
    let held = peer(&pair.pc_home()).wake_tokens.len();
    let id = pair.send("file.txt").await;
    let first = pair.push.wake().await.token;
    let second = pair.push.wake().await.token;
    assert_ne!(first, second);
    pair.phone.start().await;
    until(&pair.pc, &id, delivered).await;
    let tokens = peer(&pair.pc_home()).wake_tokens;
    let refused = hex::encode(first.encode());
    assert!(tokens.iter().all(|t| t.bytes != refused), "{held}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_token_the_relay_cannot_push_with_is_kept() {
    let mut pair = Asleep::new(30).await;
    let failed = PushOutcome::ProviderError;
    pair.push.outcomes.lock().unwrap().push_back(failed);
    let held = peer(&pair.pc_home()).wake_tokens;
    let id = pair.send("file.txt").await;
    let first = pair.push.wake().await.token;
    assert_ne!(first, pair.push.wake().await.token);
    pair.phone.start().await;
    until(&pair.pc, &id, delivered).await;
    let tokens = peer(&pair.pc_home()).wake_tokens;
    assert!(held.iter().all(|t| tokens.contains(t)), "none discarded");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_tokens_a_guardian_takes_it() {
    let mut pair = Asleep::with_guardian(2).await;
    let home = pair.pc_home();
    // Nor can the guardian wake the phone.
    let guardian = pair.guardian.as_ref().unwrap().edit_state(|office| {
        office.devices[1].wake_tokens.clear();
        office.devices[1].push_registration = None;
    });
    guardian.await.unwrap();
    let forget = pair.pc.edit_state(|pc| {
        pc.devices[0].wake_tokens.clear();
        pc.devices[0].push_registration = None;
    });
    forget.await.unwrap();
    // The PC has the card that says the other one holds.
    let holds = || {
        let card = hex::decode(&state(&home).devices[1].card).unwrap();
        let card = SignedCard::decode(&card).unwrap();
        card.unverified().guardian.is_some()
    };
    let offered = async {
        while !holds() {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    };
    let offered = tokio::time::timeout(Duration::from_secs(30), offered).await;
    offered.expect("a guardian within 30 s");
    let id = pair.send("file.txt").await;
    until(&pair.pc, &id, |s| matches!(s, SendState::HeldBy(_))).await;
    assert!(pair.push.seen.try_recv().is_err());
    assert_eq!(spools(&home), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_tokens_the_send_waits_for_the_app() {
    let mut pair = Asleep::new(2).await;
    let home = pair.pc_home();
    let forget = pair.pc.edit_state(|pc| {
        pc.devices[0].wake_tokens.clear();
        pc.devices[0].push_registration = None;
    });
    forget.await.unwrap();
    let id = pair.send("file.txt").await;
    until(&pair.pc, &id, |s| *s == OPENS).await;
    assert!(pair.push.seen.try_recv().is_err());
    assert_eq!(spools(&home), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_not_accepted_is_not_woken_and_gets_and_gives_no_token() {
    let mut pair = Asleep::new(2).await;
    let homes = [pair.pc_home(), pair.homes.path().join("phone")];
    for core in [&pair.pc, &pair.phone] {
        let edit = core.edit_state(|state| {
            state.devices[0].kind = PairKind::Person;
            state.devices[0].wake_sent = 0;
        });
        edit.await.unwrap();
    }
    // The PC holds tokens that would wake an own device.
    let held = peer(&homes[0]).wake_tokens;
    assert!(!held.is_empty());
    let id = pair.send("file.txt").await;
    until(&pair.pc, &id, |s| *s == OPENS).await;
    assert!(pair.push.seen.try_recv().is_err());
    // Starting would hand an own device fresh ones.
    pair.phone.start().await;
    let asked = async {
        while !pair.phone.transfers().iter().any(|t| t.id == id) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    // At once: the queue's own next look is 20 s away or more, up to 5 minutes.
    tokio::time::timeout(Duration::from_secs(10), asked)
        .await
        .expect("the phone is asked");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(peer(&homes[0]).wake_tokens, held);
    assert_eq!(peer(&homes[1]).wake_sent, 0);
    // The phone accepts the PC; the PC still has not accepted the phone, and keeps nothing of it.
    pair.phone.accept_first(&id, true).await.unwrap();
    until(&pair.pc, &id, delivered).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(peer(&homes[0]).wake_tokens, held);
    assert!(pair.push.seen.try_recv().is_err());
}

/// Makes every wake of `home` look `secs` older.
fn age(home: &Path, secs: u64) {
    let path = home.join("wakes.json");
    let mut log: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    for woken in log["sends"].as_object_mut().unwrap().values_mut() {
        woken["at"] = (woken["at"].as_u64().unwrap() - secs).into();
    }
    fs::write(&path, serde_json::to_vec(&log).unwrap()).unwrap();
}

/// Longer than a look takes: the direct path is given up on first.
const LOOK: Duration = Duration::from_secs(20);

/// Restarts the PC's service, which looks at the queue at once.
async fn look_again(pair: &Asleep) {
    pair.pc.stop().await;
    pair.pc.start().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_transfer_is_woken_at_most_once_per_ten_minutes() {
    let name = "a_transfer_is_woken_at_most_once_per_ten_minutes";
    if std::env::var_os(CHILD).is_none() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_QUEUE_SECS", "1")]);
    }
    let mut pair = Asleep::new(2).await;
    let first = pair.send("one.txt").await;
    let second = pair.send("two.txt").await;
    pair.push.wake().await;
    // Several looks, then a restart: the two sends share one wake.
    tokio::time::sleep(LOOK).await;
    look_again(&pair).await;
    tokio::time::sleep(LOOK).await;
    assert!(pair.push.seen.try_recv().is_err());
    for rang in [2, 3] {
        age(&pair.pc_home(), 601);
        look_again(&pair).await;
        pair.push.wake().await;
        tokio::time::sleep(LOOK).await;
        assert!(pair.push.seen.try_recv().is_err(), "one wake {rang}");
    }
    age(&pair.pc_home(), 601);
    look_again(&pair).await;
    tokio::time::sleep(LOOK).await;
    assert!(pair.push.seen.try_recv().is_err(), "no fourth wake");
    assert_eq!(state_of(&pair.pc, &first), OPENS);
    assert_eq!(state_of(&pair.pc, &second), OPENS);
    assert_eq!(spools(&pair.pc_home()), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_notice_is_at_most_2700_bytes() {
    let mut pair = Asleep::new(2).await;
    let id = pair.send("file.txt").await;
    let notice = pair.push.wake().await.notice.unwrap();
    assert!(notice.len() <= 2700, "{}", notice.len());
    let home = pair.homes.path().join("phone");
    let phone = state(&home);
    let head = Head::receive(&notice).unwrap();
    let ring = hf_core::state::prekey_ring(&phone).unwrap();
    let (_, secret) = ring
        .iter()
        .find(|(c, _)| *c == head.header.prekey_created)
        .unwrap();
    let own = hf_core::state::device_id_of(&phone).unwrap();
    let token = hf_core::state::token(&peer(&home).issued).unwrap();
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let opener = Opener::open(&head, secret, &own, now, |_| Some(TagKey::Token(token))).unwrap();
    let map = opener.manifest().control.clone().unwrap();
    let Control::WakeNotice(WakeNotice {
        transfer,
        files,
        bytes,
        fetch,
        media_type,
        ..
    }) = Control::decode(&map).unwrap()
    else {
        panic!("not a wake-notice");
    };
    assert_eq!(hex::encode(transfer), id);
    assert_eq!((files, bytes, fetch), (1, 8, 2));
    assert_eq!(media_type, None, "not an image");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_says_photos_only_when_all_are() {
    for (names, all) in [
        (["a.jpg", "b.HEIC", "c.png"], true),
        (["d.jpg", "e.png", "f.pdf"], false),
    ] {
        let mut pair = Asleep::new(2).await;
        let to = peer(&pair.pc_home()).identity;
        let files = names.map(|name| {
            let path = pair.homes.path().join(name);
            std::fs::write(&path, name).unwrap();
            FileSource::Path(path)
        });
        pair.pc.send_files(&to, files.into()).await.unwrap();
        let notice = pair.push.wake().await.notice.unwrap();
        let shown = pair.phone.on_push(&notice).await;
        let PushShown::Notice {
            count,
            mine,
            photos,
            ..
        } = shown
        else {
            panic!("not a notice");
        };
        assert_eq!((count, mine, photos), (3, false, all), "{names:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_direct_path_the_wake_leaves_within_2_s() {
    // One just heard on the local network has 2 s to answer there.
    let name = "with_no_direct_path_the_wake_leaves_within_2_s";
    if std::env::var_os(CHILD).is_none() {
        return run_child(name, &[(CHILD, "1"), ("HF_TEST_NO_LAN", "1")]);
    }
    // A busy machine may be late once; an engine that waits is late every time.
    let mut best = Duration::MAX;
    for _ in 0..3 {
        let mut pair = Asleep::new(30).await;
        let sent = std::time::Instant::now();
        pair.send("file.txt").await;
        pair.push.wake().await;
        best = best.min(sent.elapsed());
        if best < Duration::from_secs(2) {
            return;
        }
    }
    panic!("{best:?}");
}

/// Shown as a tablet, and woken as the Android device it is, also by who does not know the difference.
#[tokio::test(flavor = "multi_thread")]
async fn an_android_tablet_is_shown_as_one_and_rings() {
    let mut pair = Asleep::between(2, Platform::Linux, Platform::AndroidTablet).await;
    assert_eq!(pair.phone.device().platform, 7);
    assert_eq!(pair.pc.destinations()[0].platform, 7);
    assert_eq!(peer(&pair.pc_home()).platform, 6);
    pair.send("one.jpg").await;
    pair.push.wake().await;
}

/// The disk is full, or the file cannot be written: only this try is lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_wake_that_cannot_be_kept_leaves_the_send_waiting() {
    let mut pair = Asleep::new(2).await;
    let blocked = pair.pc_home().join("wakes.tmp");
    fs::create_dir(&blocked).unwrap();
    let id = pair.send("file.txt").await;
    until(&pair.pc, &id, |s| {
        *s == OPENS || matches!(s, SendState::Failed(..))
    })
    .await;
    assert_eq!(state_of(&pair.pc, &id), OPENS);
    assert_eq!(spools(&pair.pc_home()), 1, "its copy was deleted");
    fs::remove_dir(&blocked).unwrap();
    pair.phone.start().await;
    let got = pair.phone_steps.transfer().await;
    assert_eq!(got.names, ["file.txt"]);
    until(&pair.pc, &id, delivered).await;
}

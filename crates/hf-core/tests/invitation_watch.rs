//! A phone's link invitation leaves a pair watch: it is woken when the link is opened (wire §9.2 rule 6).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use common::Steps;
use common::push::{FakePush, Keys, open, push_relay};
use hf_core::api::{
    Core, InviteBy, PairStart, PairingStep, Platform, PushService, PushShown, receive_small,
};
use hf_core::vault::FileVault;
use hf_crypto::push::PushSecret;
use tempfile::TempDir;

/// A phone that has shown the link it invites "Ana" with, and the PC of the person invited.
struct Invited {
    push: FakePush,
    phone: Core,
    phone_steps: Steps,
    pc: Core,
    pc_steps: Steps,
    keys: Arc<Keys>,
    homes: TempDir,
    id: String,
    link: String,
}

/// With `shut`, the relay gives no push keys, so that no watch can be made.
async fn invited(shut: bool) -> Invited {
    let keys = Arc::new(Keys::default());
    let secret = PushSecret::generate(1);
    let (url, push) = push_relay(&secret, 1, Arc::clone(&keys)).await;
    let homes = TempDir::new().unwrap();
    let (phone, mut phone_steps) = open(&homes.path().join("phone"), Platform::Android, &url).await;
    let (pc, pc_steps) = open(&homes.path().join("pc"), Platform::Linux, &url).await;
    phone
        .set_push_token(PushService::Fcm, "fcm-token", "project", false)
        .await
        .unwrap();
    keys.shut.store(shut, Ordering::SeqCst);
    phone.start().await;
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: None,
        name_hint: "Ana".into(),
    };
    let id = phone.pair_start(start).await.unwrap();
    let PairingStep::ShowLink(link) = phone_steps.next().await else {
        panic!("no link")
    };
    Invited {
        push,
        phone,
        phone_steps,
        pc,
        pc_steps,
        keys,
        homes,
        id,
        link,
    }
}

impl Invited {
    async fn join(&self) -> String {
        let link = self.link.clone();
        let start = PairStart::JoinLink {
            link,
            scanned: false,
        };
        self.pc.pair_start(start).await.unwrap()
    }

    async fn pairs(&mut self, theirs: &str) {
        while !matches!(self.phone_steps.next().await, PairingStep::Emojis { .. }) {}
        while !matches!(self.pc_steps.next().await, PairingStep::Emojis { .. }) {}
        self.phone.pair_confirm(&self.id, true);
        self.pc.pair_confirm(theirs, true);
        while !matches!(self.phone_steps.next().await, PairingStep::Paired { .. }) {}
    }

    /// The notice of the next push, its watch's.
    async fn notice(&mut self) -> Vec<u8> {
        self.push.wake().await.notice.expect("a notice")
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_inviter_is_woken_when_the_link_is_opened() {
    let mut t = invited(false).await;
    // Its own connection wakes nobody.
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert!(t.push.seen.try_recv().is_err(), "it woke itself");
    t.phone.stop().await;
    let theirs = t.join().await;
    let notice = t.notice().await;
    let shown = t.phone.on_push(&notice).await;
    assert_eq!(shown, PushShown::Invitation { name: "Ana".into() });
    assert!(!format!("{shown:?}").contains("Ana"));
    // An announcement: nothing is downloaded.
    let home = t.homes.path().join("phone");
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    let inbox = home.join("inbox");
    let small = receive_small(home, inbox, vault, notice.clone(), 20, 24 << 20).await;
    assert_eq!(small.shown, shown);
    assert!(small.stored.is_empty() && small.id.is_none());
    t.phone.start().await;
    // Fixed when the app met the person before the notice was looked at: the link is used by then.
    let again = t.phone.on_push(&notice).await;
    assert!(again == shown || again == PushShown::Fixed);
    t.pairs(&theirs).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_notice_that_comes_while_it_connects_does_not_close_the_channel() {
    let mut t = invited(false).await;
    t.phone.stop().await;
    let theirs = t.join().await;
    let notice = t.notice().await;
    t.keys.far.store(true, Ordering::SeqCst);
    t.phone.start().await;
    while t.keys.channels.load(Ordering::SeqCst) == 0 {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // By then the relay counts the phone as the second, which the phone has not heard yet.
    tokio::time::sleep(Duration::from_millis(100)).await;
    t.phone.on_push(&notice).await;
    t.pairs(&theirs).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ended_invitation_and_a_forged_notice_show_the_fixed_text() {
    let mut t = invited(false).await;
    t.phone.stop().await;
    t.join().await;
    let notice = t.notice().await;
    for at in [0, notice.len() / 2, notice.len() - 1] {
        let mut forged = notice.clone();
        forged[at] ^= 1;
        assert_eq!(t.phone.on_push(&forged).await, PushShown::Fixed);
    }
    t.phone.pair_cancel(&t.id);
    assert_eq!(t.phone.on_push(&notice).await, PushShown::Fixed);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_watch_that_cannot_be_posted_keeps_no_link_back() {
    // The link is shown all the same, and pairs.
    let mut t = invited(true).await;
    assert!(t.keys.refused.load(Ordering::SeqCst) > 0);
    let theirs = t.join().await;
    t.pairs(&theirs).await;
}

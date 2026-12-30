//! The hand-over itself: what the guardian gets, a cut one, a slow one, one withdrawn, and one to
//! another relay.

use std::time::Duration;

use hf_core::control::{self, Reply};
use hf_core::state::{self, Store};
use hf_crypto::envelope::seal_hold;
use hf_crypto::ids::device_id;
use hf_delivery::SendState;
use hf_proto::common::Ext;
use hf_proto::envelope::header::Head;
use hf_proto::holder::{HoldHead, HoldInstructions};

use super::common::trio::{Trio, trio};
use super::common::{Restartable, WAITING, no_spools, pipe_only, state_of, until};
use super::fake::{
    BIG, Fake, arrived, b_is_offered, card, eventually, held_by_b, hold, home, identity, in_child,
    in_child_with, objects, paired, record, send, store, tid,
};

#[tokio::test(flavor = "multi_thread")]
async fn the_hold_cannot_be_opened_by_the_third_device() {
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    let got = b.hold().await;
    let a = store(&t, "a").load().unwrap();
    let (b_id, c_id) = (
        state::device_id_of(&b.state).unwrap(),
        state::device_id_of(&store(&t, "c").load().unwrap()).unwrap(),
    );
    let told = b.open(&got, &b_id).unwrap();
    let sent = record(&home(&t, "a").join("outgoing").join(&id));
    let c = paired(&a, "c");
    assert_eq!((told.transfer_id, told.sender), (tid(&id), identity(&a)));
    assert_eq!(told.target, card(c));
    assert_eq!(told.send_token, state::token(&c.token).unwrap());
    assert_eq!((told.objects, told.holder), (2, b_id));
    // At most the envelope's expiry; the margin is `a_guardian_half_an_hour_behind_takes_the_send`.
    assert!(Some(told.hold_until) <= sent["expires"].as_u64());
    let bytes = got.head.encode().len() as u64 + sent["objects"][0][2].as_u64().unwrap();
    assert_eq!(told.total_bytes, bytes);
    // Neither for another device, nor by one.
    assert!(b.open(&got, &c_id).is_err());
    t.a.stop().await;
    for (name, own) in [("a", b_id), ("c", c_id), ("c", b_id)] {
        let other = Fake::new(&t, name).await;
        assert!(other.open(&got, &own).is_err(), "`{name}` opened it");
    }
}

/// A guardian refuses a hold of more than 7 days by its own clock.
#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_half_an_hour_behind_takes_the_send() {
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    send(&t, "file", 9).await;
    let got = b.hold().await;
    let told = b.open(&got, &state::device_id_of(&b.state).unwrap());
    let behind = state::now() - 30 * 60;
    assert!(told.unwrap().hold_until <= behind + 7 * 24 * 3600);
    t.a.stop().await;
}

/// Puts in `b` what a hand-over of `id` leaves when it is cut after the first chunk.
async fn cut_hand_over(t: &Trio, id: &str) {
    let a = Fake::new(t, "a").await;
    let dir = home(t, "a").join("outgoing").join(id);
    let sent = record(&dir);
    let head = std::fs::read(dir.join("head")).unwrap();
    let length = |at: usize| sent["objects"][at][2].as_u64().unwrap();
    let (guardian, target) = (paired(&a.state, "b"), paired(&a.state, "c"));
    let key = state::identity_key(&a.state).unwrap();
    let guardian = card(guardian);
    let instructions = HoldInstructions {
        transfer_id: tid(id),
        sender: identity(&a.state),
        target: card(target),
        send_token: state::token(&target.token).unwrap(),
        hold_until: sent["expires"].as_u64().unwrap(),
        objects: 3,
        total_bytes: head.len() as u64 + length(0) + length(1),
        holder: device_id(&guardian.unverified().identity),
        ..HoldInstructions::default()
    };
    let hold = HoldHead {
        instructions: seal_hold(&instructions, &key, &guardian.unverified().prekey).unwrap(),
        head: Head::receive(&head).unwrap(),
        ext: Ext::default(),
    };
    a.put("b", tid(id), 0, &hold.encode()).await;
    let first = usize::try_from(length(0)).unwrap();
    let chunks = std::fs::read(dir.join("spool")).unwrap();
    a.put("b", tid(id), 1, &chunks[..first]).await;
    a.inbox.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cut_hand_over_is_completed_by_the_next_one() {
    if !in_child("hand_over::a_cut_hand_over_is_completed_by_the_next_one") {
        return;
    }
    let t = trio().await;
    t.a.start().await;
    let id = send(&t, "file", BIG).await;
    until(&t.a, &id, |s| *s == WAITING).await;
    t.a.stop().await;
    t.b.start().await;
    // `b` answers nothing to the second offer of the same transfer.
    cut_hand_over(&t, &id).await;
    eventually(|| objects(&hold(&t, &id)) == 1).await;
    t.a.start().await;
    held_by_b(&t.a, &id).await;
    eventually(|| objects(&hold(&t, &id)) == 2).await;
    t.a.stop().await;
    t.c.start().await;
    eventually(|| arrived(t.homes.path(), "file", BIG)).await;
    t.b.stop().await;
    t.c.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_hand_over_is_not_given_up() {
    if !in_child("hand_over::a_slow_hand_over_is_not_given_up") {
        return;
    }
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", BIG).await;
    let hold = b.hold().await;
    // Together longer than a push may go without progress.
    for n in [1, 2] {
        tokio::time::sleep(Duration::from_secs(10)).await;
        b.chunk(&id, n).await;
    }
    b.keep(&hold).await;
    held_by_b(&t.a, &id).await;
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_held_send_empties_the_guardian() {
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    assert!(hold(&t, &id).exists());
    t.a.cancel(&id).await.unwrap();
    eventually(|| !hold(&t, &id).exists()).await;
    assert!(matches!(state_of(&t.a, &id), SendState::Cancelled(_)));
    no_spools(&home(&t, "a")).await;
    t.a.stop().await;
    t.b.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_target_empties_the_guardian_and_nothing_arrives() {
    let t = trio().await;
    t.a.start().await;
    t.b.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    let mut all = t.a.destinations().into_iter();
    let c = all.find(|d| d.name == "c").unwrap().id;
    t.a.remove_destination(&c).await.unwrap();
    assert!(matches!(state_of(&t.a, &id), SendState::Cancelled(_)));
    eventually(|| !hold(&t, &id).exists()).await;
    // `c` does not hear that it was removed.
    t.a.stop().await;
    t.c.start().await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(!arrived(t.homes.path(), "file", 9));
    t.b.stop().await;
    t.c.stop().await;
}

/// The guardian may have all of it when the hand-over is cut, and would deliver it.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_during_the_hand_over_tells_the_guardian() {
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    b.hold().await;
    b.chunk(&id, 1).await;
    t.a.cancel(&id).await.unwrap();
    let ring = state::prekey_ring(&b.state).unwrap();
    let own = state::device_id_of(&b.state).unwrap();
    let issued = state::token(&paired(&b.state, "a").issued).unwrap();
    let a = identity(&store(&t, "a").load().unwrap());
    loop {
        let (_, _, bytes) = b.next().await;
        let told = control::open_cancel(&bytes, &ring, &own, &[(a, issued)], state::now());
        if told == Some((a, tid(&id))) {
            break;
        }
    }
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_on_another_relay_holds_it_too() {
    // `pipe_only` must also keep `b` off the local network.
    let name = "hand_over::a_guardian_on_another_relay_holds_it_too";
    if !in_child_with(name, &[("HF_TEST_NO_LAN", "1")]) {
        return;
    }
    let t = trio().await;
    let two = Restartable::start();
    t.a.start().await;
    t.b.start().await;
    // It also takes the direct path away from `b`.
    pipe_only(&t.b, &two.url).await;
    let moved = || {
        let a = store(&t, "a").load().unwrap();
        let relays = &card(paired(&a, "b")).unverified().relays.clone();
        relays.iter().any(|relay| relay.origin == two.url)
    };
    eventually(moved).await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.a.cancel(&id).await.unwrap();
    eventually(|| !hold(&t, &id).exists()).await;
    let id = send(&t, "file", 9).await;
    held_by_b(&t.a, &id).await;
    t.a.stop().await;
    t.c.start().await;
    eventually(|| arrived(t.homes.path(), "file", 9)).await;
    t.b.stop().await;
    t.c.stop().await;
}

/// The forecast names who will keep the send: not a guardian that is not asked any more.
#[tokio::test(flavor = "multi_thread")]
async fn a_guardian_that_declined_is_not_named() {
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 9).await;
    b.hold().await;
    let transfer = tid(&id);
    b.control(
        "a",
        &Reply::Decline {
            transfer,
            reason: 3,
        },
    )
    .await;
    until(&t.a, &id, |s| *s == WAITING).await;
    let mut said = String::new();
    for _ in 0..50 {
        let forecast = t.a.forecast("c", 1).await.unwrap();
        said.clone_from(&forecast.phrases[0].key);
        if said != "plan.held_by_guardian" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(said, "plan.off_sent_when_on");
    t.a.stop().await;
}

/// The chunks `a` sealed for the send `id`.
fn sealed(t: &Trio, id: &str) -> Vec<Vec<u8>> {
    let dir = home(t, "a").join("outgoing").join(id);
    let spool = std::fs::read(dir.join("spool")).unwrap();
    let objects: Vec<[usize; 3]> = serde_json::from_value(record(&dir)["objects"].clone()).unwrap();
    let object = |[_, at, len]: [usize; 3]| spool[at..at + len].to_vec();
    objects.into_iter().map(object).collect()
}

/// Three chunks, and the guardian goes away with two: they are not all sent again.
#[tokio::test(flavor = "multi_thread")]
async fn a_cut_hand_over_goes_on_where_it_was() {
    if !in_child("hand_over::a_cut_hand_over_goes_on_where_it_was") {
        return;
    }
    let t = trio().await;
    let mut b = Fake::new(&t, "b").await;
    t.a.start().await;
    b_is_offered(&t.a).await;
    let id = send(&t, "file", 2 * BIG).await;
    let hold = b.hold().await;
    b.chunk(&id, 1).await;
    b.chunk(&id, 2).await;
    // The relay tells the sender that it was taken.
    tokio::time::sleep(Duration::from_secs(3)).await;
    b.inbox.close().await;
    // Longer than a push may go without progress.
    tokio::time::sleep(Duration::from_secs(20)).await;
    let mut b = Fake::new(&t, "b").await;
    // The second comes again: it may not have been stored. The relay may still have the third for it from
    // before the cut, and only a guardian that seemed to have it all is given the first again.
    let sent = sealed(&t, &id);
    let mut got = [false; 2];
    while got != [true; 2] {
        let (transfer, n, bytes) = b.next().await;
        if transfer != tid(&id) || n == 0 {
            continue;
        }
        assert!(n != 1 || got[1], "it started again");
        let at = usize::try_from(n).unwrap() - 1;
        assert!(bytes == sent[at], "object {n} is not what was sealed");
        if at > 0 {
            got[at - 1] = true;
        }
    }
    b.keep(&hold).await;
    held_by_b(&t.a, &id).await;
    t.a.stop().await;
}

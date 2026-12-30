//! Invitations by link that wait for their person: listed, cancelled, taken up again.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::people::{People, store, strangers, strangers_on};
use common::{Restartable, Steps, options};
use hf_core::api::{Core, Event, InviteBy, PairFailure, PairStart, PairingStep};
use hf_core::state::Store;

fn link_to(name: &str, folder: Option<String>) -> PairStart {
    PairStart::InvitePerson {
        by: InviteBy::Link,
        folder,
        name_hint: name.into(),
    }
}

fn opened(link: &str) -> PairStart {
    PairStart::JoinLink {
        link: link.into(),
        scanned: false,
    }
}

/// Changes the home `a` as a restart or time would, with its `Core` closed, and opens it again.
async fn restarted(t: People, change: impl FnOnce(&mut hf_core::state::State)) -> People {
    let People {
        a,
        b,
        b_steps,
        homes,
        server,
        ..
    } = t;
    a.stop().await;
    let home = homes.path().join("a");
    drop(a);
    // The aborted task still holds its `Core` until it is polled.
    let (a, a_steps) = reopen(&home, change).await;
    People {
        a,
        b,
        a_steps,
        b_steps,
        homes,
        server,
    }
}

async fn reopen(
    home: &std::path::Path,
    change: impl FnOnce(&mut hf_core::state::State),
) -> (Core, Steps) {
    for _ in 0..100 {
        let (options, steps) = options(home);
        if let Ok(core) = Core::open(options) {
            let kept = store(home);
            let mut state = kept.load().unwrap();
            change(&mut state);
            kept.save(&state).unwrap();
            return (core, steps);
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the home stays locked");
}

async fn joins(t: &mut People, id: &str, link: &str) {
    let ends = t.end(id.to_owned(), opened(link), true).await;
    let paired = |name: &str| PairingStep::Paired { name: name.into() };
    assert_eq!(ends, (paired("b"), paired("a")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_invitation_is_listed_until_used() {
    let mut t = strangers().await;
    let (id, link) = t.shown(link_to("Ana", None)).await;
    let listed = t.a.invitations();
    assert_eq!(listed.len(), 1);
    assert_eq!((&listed[0].id, &listed[0].link), (&id, &link));
    assert_eq!(listed[0].name_hint, "Ana");
    joins(&mut t, &id, &link).await;
    assert!(t.a.invitations().is_empty() && t.state("a").invitations.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_new_destination_takes_the_name_hint() {
    let mut t = strangers().await;
    let (id, link) = t.shown(link_to("Ana", None)).await;
    joins(&mut t, &id, &link).await;
    assert_eq!(t.a.destinations()[0].name, "Ana");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_expired_invitation_leaves_the_list() {
    let mut t = strangers().await;
    let (id, _) = t.shown(link_to("Ana", None)).await;
    let mut t = restarted(t, |state| state.invitations[0].expires = 1).await;
    assert!(t.a.invitations().is_empty());
    t.a.start().await;
    let told = Event::Pairing {
        id,
        step: PairingStep::Failed(PairFailure::Expired),
    };
    while t.a_steps.event().await != told {}
    assert!(t.state("a").invitations.is_empty());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ninth_invitation_is_refused() {
    let mut t = strangers().await;
    for _ in 0..8 {
        t.shown(link_to("Ana", None)).await;
    }
    assert!(t.a.pair_start(link_to("Ana", None)).await.is_err());
    // Expired ones do not count.
    let mut t = restarted(t, |state| state.invitations[0].expires = 1).await;
    t.a.pair_start(link_to("Ana", None)).await.unwrap();
    // The one dropped to make room is told of first.
    assert_eq!(
        t.a_steps.next().await,
        PairingStep::Failed(PairFailure::Expired)
    );
    assert!(matches!(t.a_steps.next().await, PairingStep::ShowLink(_)));
    assert_eq!(t.a.invitations().len(), 8);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_invitation_cannot_be_resumed() {
    let mut t = strangers().await;
    let (id, link) = t.shown(link_to("Ana", None)).await;
    let kept = t.state("a").invitations;
    t.a.pair_cancel(&id);
    assert!(t.a.invitations().is_empty());
    // Even a state restored from before the cancel does not take it up again.
    let mut t = restarted(t, |state| state.invitations = kept).await;
    assert!(t.a.invitations().is_empty());
    t.a.start().await;
    t.b.pair_start(opened(&link)).await.unwrap();
    tokio::time::sleep(Duration::from_secs(2)).await;
    let answered = t.b_steps.waiting().into_iter();
    let mut steps = answered.filter(|e| matches!(e, Event::Pairing { .. }));
    assert!(steps.next().is_none(), "somebody answered");
    assert!(t.state("a").devices.is_empty() && t.state("a").invitations.is_empty());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_resumes_and_a_used_one_is_dropped() {
    let mut t = strangers().await;
    let (id, link) = t.shown(link_to("Ana", None)).await;
    let mut t = restarted(t, |state| {
        // And one whose link never left: dropped without a word.
        let mut orphan = state.invitations[0].clone();
        orphan.id = "orphan".into();
        orphan.shown = false;
        state.invitations.push(orphan);
    })
    .await;
    t.a.start().await;
    assert_eq!(t.state("a").invitations.len(), 1);
    joins(&mut t, &id, &link).await;
    // The entry as a death after message 1 leaves it: listed, its invite used.
    let (second, link) = t.shown(link_to("Eve", None)).await;
    let nameplate = hf_proto::pairing::Invite::from_link(&link)
        .unwrap()
        .nameplate;
    let mut t = restarted(t, |_| ()).await;
    let used = t.homes.path().join("a/used-invites");
    let mut text = std::fs::read_to_string(&used).unwrap();
    text.push_str(&hex::encode(nameplate));
    std::fs::write(&used, text + "\n").unwrap();
    t.a.start().await;
    let told = Event::Pairing {
        id: second,
        step: PairingStep::Failed(PairFailure::Used),
    };
    while t.a_steps.event().await != told {}
    assert!(t.state("a").invitations.is_empty());
    t.a.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_desktop_inviter_reconnects_by_itself() {
    let mut t = strangers_on(Restartable::start_short_channels(2)).await;
    let (id, link) = t.shown(link_to("Ana", None)).await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    let waiting = t.a_steps.waiting().into_iter();
    let mut steps = waiting.filter(|e| matches!(e, Event::Pairing { .. }));
    assert!(steps.next().is_none(), "it gave up");
    joins(&mut t, &id, &link).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refusal_ends_the_invitation_and_says_so() {
    let mut t = strangers().await;
    let (id, link) = t.shown(link_to("Ana", None)).await;
    let b_id = t.b.pair_start(opened(&link)).await.unwrap();
    assert!(matches!(t.a_steps.next().await, PairingStep::Emojis { .. }));
    assert!(matches!(t.b_steps.next().await, PairingStep::Emojis { .. }));
    t.b.pair_confirm(&b_id, false);
    t.a.pair_confirm(&id, true);
    let refused = PairingStep::Failed(PairFailure::Refused);
    assert_eq!(t.a_steps.next().await, refused);
    assert!(t.a.invitations().is_empty() && t.state("a").invitations.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_the_folder_cancels_its_invitation() {
    let mut t = strangers().await;
    let shared = t.homes.path().join("shared");
    std::fs::create_dir(&shared).unwrap();
    let folder = t.a.add_folder(shared, "shared").await.unwrap();
    t.shown(link_to("Ana", Some(folder.id.clone()))).await;
    t.shown(link_to("Eve", None)).await;
    t.a.remove_folder(&folder.id).await.unwrap();
    let left = t.a.invitations();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].name_hint, "Eve");
}

#[tokio::test(flavor = "multi_thread")]
async fn debug_output_holds_no_link() {
    let mut t = strangers().await;
    let id = t.a.pair_start(link_to("Zebedee", None)).await.unwrap();
    let event = loop {
        let event = t.a_steps.event().await;
        if matches!(event, Event::Pairing { .. }) {
            break event;
        }
    };
    let Event::Pairing {
        step: PairingStep::ShowLink(link),
        ..
    } = &event
    else {
        panic!("no link: {event:?}");
    };
    let printed = format!(
        "{event:?} {:?} {:?} {:?} {:?} {:?}",
        t.a.invitations(),
        t.state("a").invitations,
        link_to("Zebedee", None),
        opened(link),
        PairingStep::ShowCode("123456789".into()),
    );
    let secret = link.split('#').nth(1).unwrap();
    for hidden in [secret, "Zebedee", "123456789"] {
        assert!(!printed.contains(hidden), "{hidden} in {printed}");
    }
    assert!(printed.contains(&id), "{printed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_to_a_pairing_that_is_over_says_it_failed() {
    let mut t = strangers().await;
    t.a.pair_confirm("gone", true);
    let told = Event::Pairing {
        id: "gone".into(),
        step: PairingStep::Failed(PairFailure::Other),
    };
    while t.a_steps.event().await != told {}
}

/// Waits for `a` to say that the invitation `id` ended with `why`, and keeps it no more.
async fn ends(t: &mut People, id: String, why: PairFailure) {
    let told = Event::Pairing {
        id,
        step: PairingStep::Failed(why),
    };
    let heard = async { while t.a_steps.event().await != told {} };
    let heard = tokio::time::timeout(Duration::from_mins(1), heard).await;
    assert!(heard.is_ok(), "not told: {why:?}");
    assert!(t.state("a").invitations.is_empty());
}

/// The relay closes a lone channel after 2 s, so the waiting invitation is looked at again.
#[tokio::test(flavor = "multi_thread")]
async fn one_that_expires_or_is_used_while_it_waits_is_dropped() {
    let mut t = strangers_on(Restartable::start_short_channels(2)).await;
    let (id, link) = t.shown(link_to("Ana", None)).await;
    let nameplate = hf_proto::pairing::Invite::from_link(&link)
        .unwrap()
        .nameplate;
    let used = t.homes.path().join("a/used-invites");
    std::fs::write(&used, hex::encode(nameplate) + "\n").unwrap();
    ends(&mut t, id, PairFailure::Used).await;

    let (id, _) = t.shown(link_to("Eve", None)).await;
    let soon = std::time::SystemTime::UNIX_EPOCH
        .elapsed()
        .unwrap()
        .as_secs()
        + 8;
    let mut t = restarted(t, |state| state.invitations[0].expires = soon).await;
    // Alive when the app comes back.
    assert_eq!(t.a.invitations().len(), 1);
    t.a.start().await;
    ends(&mut t, id, PairFailure::Expired).await;
    t.a.stop().await;
}

//! Inviting a person and joining as one (wire §9.2 kinds 2 and 3, §9.5).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::people::{People, people, strangers};
use common::{delivered, until};
use hf_core::api::{DestinationKind, InviteBy, NoteInput, PairFailure, PairStart, PairingStep};
use hf_core::state::{self, Device, Grant, PairKind};
use hf_proto::pairing::Invite;

fn invite(by: InviteBy, folder: Option<&str>) -> PairStart {
    PairStart::InvitePerson {
        by,
        folder: folder.map(str::to_owned),
        name_hint: "b".into(),
    }
}

fn opened(link: String) -> PairStart {
    let scanned = false;
    PairStart::JoinLink { link, scanned }
}

fn paired(ends: &(PairingStep, PairingStep)) -> bool {
    let paired = |step: &PairingStep| matches!(step, PairingStep::Paired { .. });
    paired(&ends.0) && paired(&ends.1)
}

/// How many seconds the invite in `link` still lasts, and its kind.
fn read(link: &str) -> (u64, u64) {
    let invite = Invite::from_link(link).unwrap();
    (invite.expires - state::now(), invite.kind)
}

/// Pairs both as own devices.
async fn pair_own(t: &mut People) -> (PairingStep, PairingStep) {
    let (id, code) = t.shown(PairStart::InviteOwnCode).await;
    t.end(id, PairStart::JoinCode(code), false).await
}

async fn pair_person(t: &mut People) -> (PairingStep, PairingStep) {
    let (id, link) = t.shown(invite(InviteBy::Link, None)).await;
    t.end(id, opened(link), true).await
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_by_link_makes_a_person_on_both_sides() {
    let mut t = strangers().await;
    let (id, link) = t.shown(invite(InviteBy::Link, None)).await;
    assert!(link.starts_with("https://homeflight.app/i#"), "{link}");
    let (left, kind) = read(&link);
    assert_eq!(kind, 2);
    assert!((86_000..=86_400).contains(&left), "{left}");
    assert!(paired(&t.end(id, opened(link), true).await));
    let (b, a) = (t.peer("a"), t.peer("b"));
    assert_eq!((a.kind, b.kind), (PairKind::Person, PairKind::Person));
    assert_eq!(b.grant, Some(Grant { folder: None }));
    // The invited side keeps nothing more.
    assert_eq!(a.grant, None);
    assert_eq!((a.relation.len(), &a.relation), (32, &b.relation));
    assert_eq!((&a.token, &b.token), (&b.issued, &a.issued));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_qr_for_a_person_lasts_ten_minutes() {
    let mut t = strangers().await;
    let (id, link) = t.shown(invite(InviteBy::Qr, None)).await;
    let (left, kind) = read(&link);
    assert_eq!(kind, 2);
    assert!((500..=600).contains(&left), "{left}");
    let scanned = true;
    let join = PairStart::JoinLink { link, scanned };
    assert!(paired(&t.end(id, join, true).await));
    assert_eq!(t.peer("a").kind, PairKind::Person);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_folder_invite_stores_the_grant() {
    let mut t = strangers().await;
    let photos = t.homes.path().join("photos");
    std::fs::create_dir(&photos).unwrap();
    let folder = t.a.add_folder(photos, "photos").await.unwrap();
    for refused in [
        invite(InviteBy::Link, Some("00")),
        invite(InviteBy::Code, Some(&folder.id)),
    ] {
        assert!(t.a.pair_start(refused).await.is_err());
    }
    let (id, link) = t.shown(invite(InviteBy::Link, Some(&folder.id))).await;
    assert_eq!(read(&link).1, 3);
    assert!(paired(&t.end(id, opened(link), true).await));
    let id: [u8; 16] = hex::decode(&folder.id).unwrap().try_into().unwrap();
    assert_eq!(t.peer("a").grant, Some(Grant { folder: Some(id) }));
    assert_eq!(t.peer("b").grant, None);
    // A person is one destination, whatever they gave.
    let seen = t.b.destinations();
    assert_eq!((seen.len(), seen[0].name.as_str()), (1, "a"));
    assert_eq!(seen[0].folder, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_opened_person_link_is_accepted_without_scanning() {
    let t = people().await;
    assert_eq!(t.peer("b").kind, PairKind::Person);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_is_a_destination_of_kind_person() {
    let t = people().await;
    for (core, name) in [(&t.a, "b"), (&t.b, "a")] {
        let seen = core.destinations().remove(0);
        assert_eq!(seen.kind, DestinationKind::Person);
        assert_eq!((seen.name.as_str(), seen.folder), (name, None));
        core.rename_destination(&seen.id, "Ana").await.unwrap();
        assert_eq!(core.destinations()[0].name, "Ana");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn one_kind_of_pair_never_becomes_the_other() {
    const ALREADY: PairingStep = PairingStep::Failed(PairFailure::Already);
    let both = |t: &People| format!("{:?} {:?}", t.state("a").devices, t.state("b").devices);
    // Own, then as a person.
    let mut t = strangers().await;
    assert!(paired(&pair_own(&mut t).await));
    let before = both(&t);
    assert_eq!(pair_person(&mut t).await, (ALREADY, ALREADY));
    assert_eq!(both(&t), before);
    // A person, then as own.
    let mut t = people().await;
    let before = both(&t);
    assert_eq!(pair_own(&mut t).await, (ALREADY, ALREADY));
    assert_eq!(both(&t), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_code_pairs_a_person_only_when_both_say_so() {
    let mut t = strangers().await;
    let (id, code) = t.shown(invite(InviteBy::Code, None)).await;
    let join = PairStart::JoinPersonCode(code);
    assert!(paired(&t.end(id, join, true).await));
    assert_eq!(t.peer("a").kind, PairKind::Person);
    assert_eq!(t.peer("b").kind, PairKind::Person);
    for (start, as_person) in [
        (invite(InviteBy::Code, None), false),
        (PairStart::InviteOwnCode, true),
    ] {
        let mut t = strangers().await;
        let (_, code) = t.shown(start).await;
        let join = if as_person {
            PairStart::JoinPersonCode(code)
        } else {
            PairStart::JoinCode(code)
        };
        nobody_pairs(&mut t, join).await;
    }
}

/// `b` joins with `join` and it fails on both sides before either user is asked, with nothing stored.
async fn nobody_pairs(t: &mut People, join: PairStart) {
    t.b.pair_start(join).await.unwrap();
    for steps in [&mut t.a_steps, &mut t.b_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Failed(_)), "{step:?}");
    }
    assert!(t.state("a").devices.is_empty() && t.state("b").devices.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_link_that_lies_about_its_kind_pairs_nobody() {
    for (start, kind) in [
        (invite(InviteBy::Link, None), 1),
        (PairStart::InviteOwnQr, 2),
    ] {
        let mut t = strangers().await;
        let (_, link) = t.shown(start).await;
        let lie = Invite {
            kind,
            ..Invite::from_link(&link).unwrap()
        };
        let link = lie.to_link();
        let scanned = true;
        nobody_pairs(&mut t, PairStart::JoinLink { link, scanned }).await;
    }
}

/// `b` still has `a` as an own device, and has not heard that `a` removed it: neither side pairs.
#[tokio::test(flavor = "multi_thread")]
async fn when_one_side_cannot_take_the_pair_neither_keeps_it() {
    let mut t = strangers().await;
    assert!(paired(&pair_own(&mut t).await));
    let own = t.a.destinations().remove(0).id;
    t.a.remove_destination(&own).await.unwrap();
    let before = format!("{:?}", t.state("b").devices);
    let (on_a, on_b) = pair_person(&mut t).await;
    assert_eq!(on_a, PairingStep::Failed(PairFailure::Refused));
    assert_eq!(on_b, PairingStep::Failed(PairFailure::Already));
    assert!(t.state("a").devices.is_empty());
    assert_eq!(format!("{:?}", t.state("b").devices), before);
}

/// `a` removed its own `b` and invites them as a person: what is left of the pair at `b` is over.
#[tokio::test(flavor = "multi_thread")]
async fn an_own_device_that_was_removed_pairs_as_a_person() {
    let mut t = strangers().await;
    assert!(paired(&pair_own(&mut t).await));
    t.a.start().await;
    t.b.start().await;
    let own = t.a.destinations().remove(0).id;
    t.a.remove_destination(&own).await.unwrap();
    let heard = async {
        while !t.peer("b").ended_by_peer {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let heard = tokio::time::timeout(Duration::from_secs(30), heard).await;
    assert!(heard.is_ok(), "not told");
    assert!(paired(&pair_person(&mut t).await));
    let left = t.peer("b");
    assert_eq!((left.kind, left.ended_by_peer), (PairKind::Person, false));
    assert!(!left.inbox_dir.is_empty());
    let text = NoteInput::Text("hello".into());
    let id = t.a.send_note(&own, text).await.unwrap();
    let accept = async {
        while t.b.accept_first(&id, true).await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let accept = tokio::time::timeout(Duration::from_secs(30), accept).await;
    assert!(accept.is_ok(), "never asked");
    until(&t.a, &id, delivered).await;
    t.a.stop().await;
    t.b.stop().await;
}

#[test]
fn a_kind_this_version_does_not_know_is_never_own() {
    let stored = |kind: &str| {
        let text = format!(r#"{{"identity":"aa","name":"x","platform":1,"issued":"bb"{kind}}}"#);
        serde_json::from_str::<Device>(&text)
    };
    // Before people could be paired there was no kind.
    assert!(stored("").unwrap().is_own());
    assert!(stored(r#","kind":"Own""#).unwrap().is_own());
    assert!(!stored(r#","kind":"Person""#).unwrap().is_own());
    assert!(!stored(r#","kind":"Team""#).unwrap().is_own());
    for refused in ["null", "7", r#"{"Team":[1]}"#] {
        let device = stored(&format!(r#","kind":{refused}"#));
        assert!(device.is_err(), "{refused}");
    }
}

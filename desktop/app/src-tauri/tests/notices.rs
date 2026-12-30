//! The notices of an engine that no window listens to.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::{Pair, paired_by};
use hf_core::api::{Destination, Direction, Event, PairingStep, Phrase, Transfer};
use hf_delivery::{FailReason, SendState, WaitReason};
use homeflight_lib::commands::pairing::{By, PairStart};
use homeflight_lib::commands::send::NoteArg;
use homeflight_lib::notices::system::NewDevice;
use homeflight_lib::notices::{About, Notice, Notices, Outside, kind_of};
use homeflight_lib::state::AppState;
use homeflight_lib::texts::keep;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

/// In place of the system and the window.
#[derive(Default)]
struct Shown<'a> {
    app: Option<&'a AppState>,
    invited: Option<&'a str>,
    notices: Mutex<Vec<Notice>>,
    joined: Mutex<Vec<String>>,
}

impl Outside for Shown<'_> {
    fn destinations(&self) -> Option<Vec<Destination>> {
        Some(self.app?.core().ok()?.destinations())
    }

    fn invited(&self, id: &str) -> Option<String> {
        let told = self.invited.map(str::to_owned);
        told.or_else(|| self.app?.invited(id))
    }

    fn show(&self, notice: &Notice) {
        self.notices.lock().unwrap().push(notice.clone());
    }

    fn joined(&self, name: &str) {
        self.joined.lock().unwrap().push(name.to_owned());
    }
}

impl Shown<'_> {
    fn take(&self) -> Vec<Notice> {
        std::mem::take(&mut *self.notices.lock().unwrap())
    }
}

fn english() {
    keep(TempDir::new().unwrap().path(), "en", true);
}

fn notice(about: About, title: &str, body: &str) -> Notice {
    Notice::new(about, title.to_owned(), body.to_owned())
}

/// An app whose events are heard here, each thing in a burst of its own.
struct Heard<'a> {
    notices: Notices,
    events: &'a mut UnboundedReceiver<Event>,
    out: Shown<'a>,
    now: Instant,
}

impl<'a> Heard<'a> {
    fn new(app: &'a AppState, events: &'a mut UnboundedReceiver<Event>) -> Self {
        let notices = Notices::default();
        notices.remember(&app.core().unwrap());
        let out = Shown {
            app: Some(app),
            ..Shown::default()
        };
        let now = Instant::now();
        Heard {
            notices,
            events,
            out,
            now,
        }
    }

    /// What is said until something is, and in the second after it.
    async fn next(&mut self) -> Vec<Notice> {
        self.now += Duration::from_secs(3);
        let mut left = Duration::from_mins(1);
        while let Ok(event) = tokio::time::timeout(left, self.events.recv()).await {
            self.notices.hear(&event.unwrap(), self.now, &self.out);
            if !self.out.notices.lock().unwrap().is_empty() {
                left = Duration::from_secs(1);
            }
        }
        self.out.take()
    }
}

fn file(pair: &TempDir, name: &str) -> Vec<PathBuf> {
    let path = pair.path().join(name);
    fs::write(&path, b"abc").unwrap();
    vec![path]
}

fn note(value: serde_json::Value) -> NoteArg {
    serde_json::from_value(value).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn what_arrives_is_said_once_with_no_window() {
    english();
    let mut pair = paired_by(PairStart::InviteOwnCode).await;
    let Pair {
        a,
        b,
        b_events,
        homes,
        ..
    } = &mut pair;
    let mut heard = Heard::new(b, b_events);
    let to = a.destinations().unwrap().remove(0).id;
    let place = "Downloads › Homeflight";

    a.send_files(&to, file(homes, "beach.jpg")).await.unwrap();
    let body = format!("beach.jpg\n{place}");
    let photo = notice(About::Arrival, "a sent you a photo", &body);
    assert_eq!(heard.next().await, [photo]);

    a.send_files(&to, file(homes, "salary.pdf")).await.unwrap();
    let body = format!("salary.pdf\n{place}");
    let pdf = notice(About::Arrival, "a sent you a file", &body);
    assert_eq!(heard.next().await, [pdf]);

    let link = json!({ "kind": "link", "url": "https://example.org/x" });
    a.send_note(&to, note(link)).await.unwrap();
    let link = notice(About::Arrival, "a sent you a link", "example.org");
    assert_eq!(heard.next().await, [link]);

    let text = json!({ "kind": "text", "text": "the key is 1234" });
    a.send_note(&to, note(text)).await.unwrap();
    let text = notice(About::Arrival, "a sent you a text", "");
    assert_eq!(heard.next().await, [text]);

    // A name the receiver chose is the one said.
    let from = b.destinations().unwrap().remove(0).id;
    b.rename_destination(&from, "Marta").await.unwrap();
    a.send_note(&to, note(json!({ "kind": "text", "text": "hi" })))
        .await
        .unwrap();
    let text = notice(About::Arrival, "Marta sent you a text", "");
    assert_eq!(heard.next().await, [text]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_first_send_asks_then_arrives_and_a_refusal_is_told_to_its_sender() {
    english();
    let mut pair = paired_by(PairStart::InvitePerson {
        by: By::Code,
        folder: None,
        name_hint: "b".to_owned(),
    })
    .await;
    let Pair {
        a,
        b,
        a_events,
        b_events,
        homes,
    } = &mut pair;
    // `a`, who invited, is asked nothing; `b` is.
    let mut sender = Heard::new(a, a_events);
    let mut heard = Heard::new(b, b_events);
    let to = a.destinations().unwrap().remove(0).id;
    let ask = notice(About::Ask, "a wants to send you 1 photo (3 byte)", "");

    let id = a.send_files(&to, file(homes, "one.jpg")).await.unwrap();
    assert_eq!(heard.next().await, std::slice::from_ref(&ask));
    // A start with the question open does not ask again.
    let again = Notices::default();
    again.remember(&b.core().unwrap());
    for transfer in b.core().unwrap().transfers() {
        again.hear(&Event::Transfer(transfer), heard.now, &heard.out);
    }
    assert_eq!(heard.out.take(), []);
    b.accept_first(&id, false).await.unwrap();
    let refused = notice(About::Failure, "It was not accepted on b", "");
    assert_eq!(sender.next().await, [refused]);

    let id = a.send_files(&to, file(homes, "two.jpg")).await.unwrap();
    assert_eq!(heard.next().await, [ask]);
    b.accept_first(&id, true).await.unwrap();
    let said = heard.next().await;
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].title, "a sent you a photo");
    assert!(said[0].body.starts_with("two.jpg\n"), "{said:?}");

    // In the Downloads of a computer, what a person sends lands in their own directory.
    let all = b.core().unwrap().transfers();
    let mut got = all.into_iter().find(|t| t.id == id).unwrap();
    got.id = "another".to_owned();
    got.path = Some(PathBuf::from("/home/me/Downloads/Homeflight/a"));
    let later = heard.now + Duration::from_mins(1);
    heard.notices.hear(&Event::Transfer(got), later, &heard.out);
    let body = "two.jpg\nDownloads › Homeflight › a";
    let photo = notice(About::Arrival, "a sent you a photo", body);
    assert_eq!(heard.out.take(), [photo]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_joins_is_said_unless_it_was_paired_here() {
    english();
    let mut pair = paired_by(PairStart::InviteOwnCode).await;
    let out = Shown {
        app: Some(&pair.b),
        ..Shown::default()
    };
    let now = Instant::now();
    // The memory of before it joined.
    let notices = Notices::default();
    notices.hear(&Event::Destinations, now, &out);
    notices.hear(&Event::Destinations, now, &out);
    let body = "If it was not you, remove it in Settings.";
    let joined = notice(About::Other, "a has joined your devices", body);
    assert_eq!(out.take(), [joined]);
    assert_eq!(*out.joined.lock().unwrap(), ["a"]);

    let notices = Notices::default();
    while let Ok(event) = pair.b_events.try_recv() {
        notices.hear(&event, now, &out);
    }
    notices.hear(&emojis(false), now, &out);
    notices.hear(&Event::Destinations, now, &out);
    assert_eq!(out.take(), []);

    // A person's pairing does not hide it.
    let notices = Notices::default();
    notices.hear(&emojis(true), now, &out);
    notices.hear(&Event::Destinations, now, &out);
    assert_eq!(out.take().len(), 1);

    let dir = TempDir::new().unwrap();
    assert_eq!(NewDevice::kept(dir.path()), None);
    let device = NewDevice {
        name: "a".to_owned(),
        at: 7,
    };
    device.keep(dir.path());
    assert_eq!(NewDevice::kept(dir.path()), Some(device));
}

fn emojis(person: bool) -> Event {
    Event::Pairing {
        id: "p".to_owned(),
        step: PairingStep::Emojis {
            emojis: ["a", "b", "c", "d"].map(Into::into),
            peer_name: "a".to_owned(),
            platform: 0,
            person,
        },
    }
}

fn transfer(id: &str, direction: Direction, state: SendState) -> Transfer {
    Transfer {
        id: id.to_owned(),
        direction,
        peer: "00".to_owned(),
        peer_name: "Ana".to_owned(),
        names: vec![format!("{id}.jpg")],
        bytes: 3_450_000,
        state,
        phrase: Phrase {
            key: String::new(),
            params: Vec::new(),
        },
        updated: 0,
        folder: Some("Photos".to_owned()),
        path: None,
        note: None,
        action: None,
        can_retry: false,
        can_cancel: false,
    }
}

/// The titles said of `all`, each at its millisecond.
fn titles(all: Vec<(u64, Transfer)>) -> Vec<String> {
    english();
    let (notices, out, start) = (Notices::default(), Shown::default(), Instant::now());
    for (at, transfer) in all {
        let now = start + Duration::from_millis(at);
        notices.hear(&Event::Transfer(transfer), now, &out);
    }
    out.take().into_iter().map(|n| n.title).collect()
}

const ARRIVED: &str = "Ana sent you a photo";
const ASKS: &str = "Ana wants to send you 1 photo (3.5 MB)";
const NO_ROOM: &str = "No space on Ana";

fn got(id: &str) -> Transfer {
    transfer(id, Direction::Received, SendState::Delivered(0))
}

fn failed(id: &str) -> Transfer {
    transfer(
        id,
        Direction::Sent,
        SendState::Failed(FailReason::NoSpace, 0),
    )
}

#[test]
fn a_burst_is_one_notice_but_a_question_and_a_failure_are_never_lost() {
    let asks = |id| {
        transfer(
            id,
            Direction::Received,
            SendState::Waiting(WaitReason::Accept),
        )
    };
    let burst = vec![
        (0, got("1")),
        (900, got("2")),
        (1999, got("3")),
        (2000, got("4")),
    ];
    assert_eq!(titles(burst), [ARRIVED, ARRIVED]);
    let mixed = vec![
        (0, got("1")),
        (10, asks("2")),
        (20, failed("3")),
        (30, got("4")),
    ];
    assert_eq!(titles(mixed), [ARRIVED, ASKS, NO_ROOM]);
    // Ten sends that fail together say it once; later it is news again.
    let same = vec![(0, failed("1")), (10, failed("2")), (3000, failed("3"))];
    assert_eq!(titles(same), [NO_ROOM, NO_ROOM]);
}

#[test]
fn only_a_send_that_waited_says_that_it_was_delivered() {
    let sent = |id, state| transfer(id, Direction::Sent, state);
    let waits = sent("1", SendState::Waiting(WaitReason::DeviceOn));
    let done = |id| sent(id, SendState::Delivered(0));
    let all = vec![
        (0, waits),
        (10, done("2")),
        (5000, done("1")),
        (9000, done("1")),
    ];
    assert_eq!(titles(all), ["Delivered to Ana"]);
    let never = transfer("3", Direction::Received, SendState::Expired(0));
    let cancelled = sent("4", SendState::Cancelled(0));
    assert!(titles(vec![(0, never), (9000, cancelled)]).is_empty());
}

#[test]
fn a_failure_is_said_once_also_when_the_page_says_it_too() {
    english();
    let (notices, out, now) = (Notices::default(), Shown::default(), Instant::now());
    notices.hear(&Event::Transfer(failed("1")), now, &out);
    notices.say(&notice(About::Failure, NO_ROOM, ""), now, &out);
    assert_eq!(out.take(), [notice(About::Failure, NO_ROOM, "")]);
}

#[test]
fn the_kind_is_that_of_the_names() {
    let kind = |names: &[&str]| kind_of(&names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>());
    assert_eq!(kind(&["a.jpg", "b.HEIC"]), "photos");
    assert_eq!(kind(&["a.mp4", "b.mov"]), "videos");
    assert_eq!(kind(&["a.jpeg", "b.mov"]), "media");
    for other in [&["a.jpg", "b.pdf"][..], &["jpg"], &["a.jpg.zip"], &[]] {
        assert_eq!(kind(other), "files", "{other:?}");
    }
}

#[test]
fn the_question_of_a_device_of_mine_is_no_notice() {
    let (notices, out) = (Notices::default(), Shown::default());
    notices.hear(&emojis(false), Instant::now(), &out);
    assert!(out.take().is_empty());
}

#[test]
fn only_a_first_send_brings_back_what_was_put_off() {
    let (notices, mut out) = (Notices::default(), Shown::default());
    out.invited = Some("Ana");
    notices.hear(&emojis(true), Instant::now(), &out);
    assert!(!out.take()[0].first_send);
    assert!(Notice::new(About::Ask, String::new(), String::new()).first_send);
}

//! An invitation by link that is opened while no window is there, between two engines.
#![allow(clippy::unwrap_used)]

mod common;

use std::sync::Mutex;
use std::time::{Duration, Instant};

use common::{opened, step, strangers};
use hf_core::api::{Destination, Event, PairingStep};
use homeflight_lib::commands::pairing::{By, PairStart};
use homeflight_lib::notices::{Notice, Notices, Outside};
use homeflight_lib::state::AppState;
use homeflight_lib::texts::keep;
use serde_json::json;
use tempfile::TempDir;
use tokio::sync::mpsc::UnboundedReceiver;

/// In place of the system; what it is asked goes to the app, as in the real one.
struct Shown<'a>(&'a AppState, Mutex<Option<String>>);

impl Outside for Shown<'_> {
    fn destinations(&self) -> Option<Vec<Destination>> {
        Some(self.0.core().ok()?.destinations())
    }

    fn invited(&self, id: &str) -> Option<String> {
        self.0.invited(id)
    }

    fn show(&self, notice: &Notice) {
        *self.1.lock().unwrap() = Some(notice.title.clone());
    }

    fn joined(&self, _: &str) {}
}

/// The first notice of what `app` hears.
async fn told(app: &AppState, events: &mut UnboundedReceiver<Event>) -> String {
    let (notices, out) = (Notices::default(), Shown(app, Mutex::default()));
    loop {
        let event = tokio::time::timeout(Duration::from_secs(20), events.recv()).await;
        notices.hear(&event.unwrap().unwrap(), Instant::now(), &out);
        if let Some(title) = out.1.lock().unwrap().take() {
            return title;
        }
    }
}

fn english() {
    keep(TempDir::new().unwrap().path(), "en", true);
}

/// `app` invites Ana by link: the id and the link.
async fn invite(app: &AppState, events: &mut UnboundedReceiver<Event>) -> (String, String) {
    let ana = PairStart::InvitePerson {
        by: By::Link,
        folder: None,
        name_hint: "Ana".to_owned(),
    };
    let id = app.pair_start(ana).await.unwrap();
    match step(events).await {
        PairingStep::ShowLink(link) => (id, link),
        other => unreachable!("no link to show: {other:?}"),
    }
}

/// Joins with `link` and says yes; the id.
async fn join_link(app: &AppState, events: &mut UnboundedReceiver<Event>, link: String) -> String {
    let scanned = false;
    let id = app.pair_start(PairStart::JoinLink { link, scanned }).await;
    let id = id.unwrap();
    let asked = step(events).await;
    assert!(matches!(asked, PairingStep::Emojis { .. }), "{asked:?}");
    assert_eq!(app.pair_news()["steps"][0]["inviter"], false);
    app.pair_confirm(&id, true).unwrap();
    id
}

const OPENED: &str = "The link for Ana has been opened. It is waiting for you to finish.";

#[tokio::test]
async fn an_invitation_opened_with_no_window_is_told_and_waits_for_one() {
    english();
    let mut pair = strangers().await;
    let (id, link) = invite(&pair.a, &mut pair.a_events).await;
    join_link(&pair.b, &mut pair.b_events, link).await;
    assert_eq!(told(&pair.a, &mut pair.a_events).await, OPENED);

    // The window comes up, goes with no answer and comes up again: the question is still there.
    for _ in 0..2 {
        let news = pair.a.pair_news();
        assert_eq!(news["steps"][0]["id"], json!(id), "{news}");
        assert_eq!(news["steps"][0]["step"]["kind"], "emojis");
        assert_eq!(news["steps"][0]["inviter"], true);
        assert_eq!(news["steps"][0]["step"]["peerName"], "Ana");
        pair.a.window_gone();
    }
    let _ = pair.a.pair_news();
    pair.a.pair_confirm(&id, true).unwrap();
    pair.a.window_gone();
    let joined = step(&mut pair.a_events).await;
    assert!(matches!(&joined, PairingStep::Paired { name } if name == "Ana"));
    // Its end is said by the next window, once, and the question never again.
    let news = pair.a.pair_news();
    assert_eq!(news["answered"], json!([id]));
    let end = json!([{ "id": id, "step": { "kind": "paired", "name": "Ana" }, "inviter": true }]);
    assert_eq!(news["steps"], end);
    assert_eq!(pair.a.pair_news()["steps"], json!([]));
}

#[tokio::test]
async fn an_invitation_of_an_earlier_run_is_told_with_its_name() {
    english();
    let mut pair = strangers().await;
    let (_, link) = invite(&pair.a, &mut pair.a_events).await;
    pair.a.close().await;
    drop(pair.a);
    let (a, mut a_events) = opened(&pair.homes, "a");
    a.recall_invited();
    a.core().unwrap().start().await;
    join_link(&pair.b, &mut pair.b_events, link).await;
    assert_eq!(told(&a, &mut a_events).await, OPENED);
}

#[tokio::test]
async fn a_question_that_failed_unanswered_is_not_asked_and_one_after_yes_is_said() {
    for yes in [false, true] {
        let mut pair = strangers().await;
        let (id, link) = invite(&pair.a, &mut pair.a_events).await;
        let link = PairStart::JoinLink {
            link,
            scanned: false,
        };
        let other = pair.b.pair_start(link).await.unwrap();
        assert!(matches!(
            step(&mut pair.a_events).await,
            PairingStep::Emojis { .. }
        ));
        if yes {
            pair.a.pair_confirm(&id, true).unwrap();
        }
        step(&mut pair.b_events).await;
        pair.b.pair_confirm(&other, false).unwrap();
        let end = step(&mut pair.a_events).await;
        assert!(matches!(end, PairingStep::Failed(_)), "{end:?}");
        let news = pair.a.pair_news();
        let said = news["steps"].as_array().unwrap();
        assert_eq!(said.len(), usize::from(yes), "{news}");
        if yes {
            assert_eq!(said[0]["step"]["kind"], "failed");
        }
    }
}

/// What the system's notices are told, by the app itself. The pictures are up on both sides, so the
/// engine no longer lists the invitation. Windows only: an app in a test needs no display there.
#[cfg(windows)]
#[tokio::test]
async fn the_app_knows_who_an_opened_invitation_was_for() {
    let mut pair = strangers().await;
    let (id, link) = invite(&pair.a, &mut pair.a_events).await;
    join_link(&pair.b, &mut pair.b_events, link).await;
    let asked = step(&mut pair.a_events).await;
    assert!(matches!(asked, PairingStep::Emojis { .. }), "{asked:?}");

    let mut context: tauri::Context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default().any_thread();
    let app = app.build(context).unwrap();
    tauri::Manager::manage(&app, pair.a);

    let name = Outside::invited(app.handle(), &id);
    assert_eq!(name.as_deref(), Some("Ana"));
}

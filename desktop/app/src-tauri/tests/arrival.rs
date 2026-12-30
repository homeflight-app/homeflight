//! Links and texts between two paired [`AppState`]s, with a fake browser and clipboard.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

#[cfg(unix)]
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::{Pair, paired_apps, paired_on};
use hf_core::api::{Event, SurfaceState};
use hf_delivery::{Act, Action};
use homeflight_lib::commands::arrival::{Opener, Page, clear_after};
use homeflight_lib::commands::pairing::PairStart;
use homeflight_lib::commands::send::NoteArg;
use homeflight_lib::commands::settings::Settings;
use homeflight_lib::state::AppState;
#[cfg(unix)]
use homeflight_lib::surface::locked_by;
use serde_json::{Value, json};
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Clone, Default)]
struct Fake(Arc<Mutex<Seen>>);

#[derive(Default)]
struct Seen {
    opened: Vec<String>,
    clipboard: Option<String>,
}

impl Fake {
    fn opened(&self) -> Vec<String> {
        self.0.lock().unwrap().opened.clone()
    }
}

impl Opener for Fake {
    fn url(&self, url: &str) -> bool {
        self.0.lock().unwrap().opened.push(url.to_owned());
        true
    }

    fn folder(&self, dir: &Path) -> bool {
        self.url(&dir.to_string_lossy())
    }

    fn copied(&self) -> Option<String> {
        self.0.lock().unwrap().clipboard.clone()
    }

    fn set_clipboard(&self, text: String) -> bool {
        self.0.lock().unwrap().clipboard = Some(text);
        true
    }
}

fn note(value: Value) -> NoteArg {
    serde_json::from_value(value).unwrap()
}

/// Sends `value` from `a` and returns its id once `b` lists it.
async fn delivered(a: &AppState, b: &AppState, value: Value) -> String {
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_note(&to, note(value)).await.unwrap();
    let listed = async {
        while !b
            .transfers()
            .unwrap()
            .iter()
            .any(|t| t["id"] == id.as_str())
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let listed = tokio::time::timeout(Duration::from_mins(1), listed).await;
    listed.expect("received within a minute");
    id
}

const URL: &str = "https://example.org/a?b=1";

#[test]
fn the_pages_of_the_website_are_two_and_in_the_users_language() {
    let page = |name: &str| serde_json::from_value::<Page>(json!(name));
    let (privacy, terms) = (page("privacy").unwrap(), page("terms").unwrap());
    assert_eq!(privacy.url("en"), "https://homeflight.app/privacy/");
    assert_eq!(terms.url("en"), "https://homeflight.app/terms/");
    assert_eq!(privacy.url("gl"), "https://homeflight.app/gl/privacy/");
    assert_eq!(terms.url("pt"), "https://homeflight.app/pt/terms/");
    // Nothing else that the page asks for is an address.
    assert!(page("https://example.org").is_err());
}

#[test]
fn every_language_of_the_app_has_its_pages_in_the_website() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let mut languages = 0;
    for entry in std::fs::read_dir(root.join("i18n")).unwrap() {
        let file = entry.unwrap().path();
        if file.extension().is_none_or(|kind| kind != "json") {
            continue;
        }
        languages += 1;
        let lang = file.file_stem().unwrap().to_str().unwrap();
        for page in [Page::Privacy, Page::Terms] {
            let url = page.url(lang);
            let path = url.strip_prefix("https://homeflight.app/").unwrap();
            let index = root.join("site").join(path).join("index.html");
            assert!(index.is_file(), "{url} is no page: {}", index.display());
        }
    }
    assert!(languages >= 7, "{languages} languages");
}

#[tokio::test(flavor = "multi_thread")]
async fn send_note_returns_a_transfer_id() {
    let (a, _b, _homes) = paired_apps().await;
    let to = a.destinations().unwrap().remove(0).id;
    let link = note(json!({ "kind": "link", "url": URL }));
    let id = a.send_note(&to, link).await.unwrap();
    assert_eq!(a.transfers().unwrap()[0]["id"], id.as_str());
    let script = note(json!({ "kind": "link", "url": "javascript:alert(1)" }));
    assert_eq!(a.send_note(&to, script).await.unwrap_err().code, "usage");
}

#[tokio::test(flavor = "multi_thread")]
async fn open_link_reads_the_url_from_the_record_not_from_the_caller() {
    let (a, b, _homes) = paired_apps().await;
    let id = delivered(&a, &b, json!({ "kind": "link", "url": URL })).await;
    let fake = Fake::default();
    assert_eq!(b.open_link(&fake, URL).unwrap_err().code, "usage");
    // What this device sent is not opened.
    assert_eq!(a.open_link(&fake, &id).unwrap_err().code, "usage");
    assert!(fake.opened().is_empty());
    b.open_link(&fake, &id).unwrap();
    assert_eq!(fake.opened(), [URL]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_record_without_a_link_cannot_be_opened() {
    let (a, b, _homes) = paired_apps().await;
    let id = delivered(&a, &b, json!({ "kind": "text", "text": URL })).await;
    let fake = Fake::default();
    assert_eq!(b.open_link(&fake, &id).unwrap_err().code, "usage");
    assert_eq!(b.open_file(&fake, &id).unwrap_err().code, "usage");
    assert!(fake.opened().is_empty());
    b.copy_text(&fake, &id).unwrap();
    assert_eq!(fake.copied().as_deref(), Some(URL));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_button_action_performs_nothing() {
    let (a, b, _homes) = paired_apps().await;
    let id = delivered(&a, &b, json!({ "kind": "link", "url": URL })).await;
    let fake = Fake::default();
    for action in [Action::Button(Act::OpenLink), Action::Show] {
        b.perform(&fake, &id, action).unwrap();
    }
    assert!(fake.opened().is_empty());
    b.perform(&fake, &id, Action::Auto(Act::OpenLink)).unwrap();
    assert_eq!(fake.opened(), [URL]);
}

/// A computer whose session is open and in front: `NoSurface` counts as locked, where nothing acts.
struct InUse;

impl SurfaceState for InUse {
    fn locked(&self) -> bool {
        false
    }

    fn focused(&self) -> bool {
        true
    }

    fn phone(&self) -> bool {
        false
    }
}

/// Turns on everything the app may do by itself.
async fn all_by_itself(app: &AppState) {
    let on = json!({
        "keepHistory": true, "guardian": false, "openLinks": true,
        "copyTexts": true, "openFiles": true,
    });
    let on: Settings = serde_json::from_value(on).unwrap();
    app.set_settings(on).await.unwrap();
}

/// What the app's sink does with every event heard so far; how many asked for something.
fn act_on(app: &AppState, events: &mut UnboundedReceiver<Event>, fake: &Fake) -> usize {
    let mut asked = 0;
    while let Ok(event) = events.try_recv() {
        if let Event::Act { id, action } = event {
            asked += usize::from(matches!(action, Action::Auto(_)));
            app.perform(fake, &id, action).unwrap();
        }
    }
    asked
}

/// Waits until the engine has said what to do with `id`.
async fn decided(events: &mut UnboundedReceiver<Event>, id: &str) -> Action {
    let heard = async {
        loop {
            match events.recv().await.expect("the engine is there") {
                Event::Act { id: of, action } if of == id => return action,
                _ => {}
            }
        }
    };
    let heard = tokio::time::timeout(Duration::from_mins(1), heard).await;
    heard.expect("an action within a minute")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_added_today_gets_a_button_and_after_a_day_is_done_by_itself() {
    let mut pair = paired_on(PairStart::InviteOwnCode, Arc::new(InUse)).await;
    all_by_itself(&pair.b).await;
    let (a, b, fake) = (&pair.a, &pair.b, Fake::default());

    let id = delivered(a, b, json!({ "kind": "link", "url": URL })).await;
    let action = decided(&mut pair.b_events, &id).await;
    assert_eq!(action, Action::Button(Act::OpenLink));
    b.perform(&fake, &id, action).unwrap();
    assert!(fake.opened().is_empty());
    // What the engine says of the same link a day later.
    b.perform(&fake, &id, Action::Auto(Act::OpenLink)).unwrap();
    assert_eq!(fake.opened(), [URL]);

    let id = delivered(a, b, json!({ "kind": "text", "text": "hello" })).await;
    b.perform(&fake, &id, Action::Auto(Act::Copy)).unwrap();
    assert_eq!(fake.copied().as_deref(), Some("hello"));

    // A file is never opened: at most its folder is shown.
    let file = pair.homes.path().join("run.sh");
    std::fs::write(&file, b"echo").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    let arrived = async {
        while b.received_dir(&id).is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let arrived = tokio::time::timeout(Duration::from_mins(1), arrived).await;
    arrived.expect("received within a minute");
    let fake = Fake::default();
    b.perform(&fake, &id, Action::Auto(Act::OpenFile)).unwrap();
    let folder = b.received_dir(&id).unwrap();
    assert_eq!(fake.opened(), [folder.to_string_lossy()]);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_another_person_sends_is_done_by_itself() {
    let invite = json!({
        "kind": "invitePerson", "by": "code", "folder": null, "nameHint": "Ana",
    });
    let invite: PairStart = serde_json::from_value(invite).unwrap();
    let Pair {
        a,
        b,
        mut b_events,
        homes: _homes,
        ..
    } = paired_on(invite, Arc::new(InUse)).await;
    all_by_itself(&b).await;
    let fake = Fake::default();
    let to = a.destinations().unwrap().remove(0).id;
    let values = [
        json!({ "kind": "link", "url": URL }),
        json!({ "kind": "text", "text": "hello" }),
        json!({ "kind": "text", "text": "123456" }),
    ];
    let mut first = true;
    for value in values {
        let id = a.send_note(&to, note(value)).await.unwrap();
        if first {
            // The first send of a person waits for a yes.
            let asked = async {
                loop {
                    let event = b_events.recv().await.expect("the engine is there");
                    if matches!(&event, Event::FirstSend { id: of, .. } if *of == id) {
                        return;
                    }
                }
            };
            let asked = tokio::time::timeout(Duration::from_mins(1), asked).await;
            asked.expect("asked within a minute");
            b.accept_first(&id, true).await.unwrap();
            first = false;
        }
        let action = decided(&mut b_events, &id).await;
        assert!(!matches!(action, Action::Auto(_)), "{action:?}");
        b.perform(&fake, &id, action).unwrap();
    }
    assert_eq!(act_on(&b, &mut b_events, &fake), 0);
    assert!(fake.opened().is_empty());
    assert_eq!(fake.copied(), None);
    let all = b.transfers().unwrap();
    assert_eq!(all.len(), 3);
    for t in all {
        assert_ne!(t["action"]["kind"], "auto", "{t}");
    }
}

#[tokio::test]
async fn a_code_is_cleared_only_while_the_clipboard_still_holds_it() {
    let fake = Fake::default();
    fake.set_clipboard("123456".into());
    clear_after(fake.clone(), "123456".into(), Duration::ZERO).await;
    assert_eq!(fake.copied().as_deref(), Some(""));
    fake.set_clipboard("other".into());
    clear_after(fake.clone(), "123456".into(), Duration::ZERO).await;
    assert_eq!(fake.copied().as_deref(), Some("other"));
}

#[cfg(unix)]
#[test]
fn an_unreadable_session_counts_as_locked() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::TempDir::new().unwrap();
    let script = |name: &str, body: &str| {
        let path = dir.path().join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path.to_str().unwrap().to_owned()
    };
    let no = script("no", "printf 'LockedHint=no\\nActive=yes\\n'");
    assert!(!locked_by(&["/missing", &no], Some("c2")));
    for session in [None, Some(""), Some("-H")] {
        assert!(locked_by(&[&no], session), "{session:?}");
    }
    assert!(locked_by(&["/missing"], Some("2")));
    let failing = script("failing", "printf 'LockedHint=no\\nActive=yes\\n'; exit 1");
    let silent = script("silent", "true");
    let yes = script("yes", "printf 'LockedHint=yes\\nActive=yes\\n'");
    let late = script("late", "exec sleep 5; echo no");
    // Some desktops lock by going to the login screen, and leave the hint as it was.
    let behind = script("behind", "printf 'LockedHint=no\\nActive=no\\n'");
    for program in [failing, silent, yes, late, behind] {
        assert!(locked_by(&[&program], Some("2")), "{program}");
    }
}

//! The commands the screens call, over two paired [`AppState`]s, without a window.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::time::Duration;

use common::paired_apps;
use homeflight_lib::commands::pairing::PairStart;
use homeflight_lib::commands::settings::Settings;
use homeflight_lib::state::AppState;
use serde_json::Value;

fn invoked(source: &str) -> impl Iterator<Item = String> {
    let calls = source.split("invoke('").skip(1);
    calls.filter_map(|call| Some(call.split_once('\'')?.0.to_owned()))
}

#[test]
fn every_invoke_has_a_command() {
    let screens = concat!(
        include_str!("../../src/lib/api/tauri.ts"),
        include_str!("../../src/lib/api/index.ts"),
    );
    let invoked: BTreeSet<String> = invoked(screens).collect();
    let lib = include_str!("../src/lib.rs");
    let (_, list) = lib.split_once("generate_handler![").unwrap();
    let (list, _) = list.split_once(']').unwrap();
    let handled: BTreeSet<String> = list
        .split(',')
        .filter_map(|path| path.trim().rsplit("::").next())
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect();
    assert_eq!(invoked, handled);
}

async fn received(app: &AppState) -> Value {
    let arrived = async {
        loop {
            let all = app.transfers().unwrap();
            if let Some(t) = all.into_iter().find(|t| t["direction"] == "received") {
                return t;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let arrived = tokio::time::timeout(Duration::from_mins(1), arrived).await;
    arrived.expect("received within a minute")
}

#[tokio::test(flavor = "multi_thread")]
async fn send_files_returns_a_transfer_id_and_it_arrives() {
    let (a, b, homes) = paired_apps().await;
    let file = homes.path().join("note.txt");
    fs::write(&file, b"abc").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    assert_eq!(a.transfers().unwrap()[0]["id"], id.as_str());
    let got = received(&b).await;
    assert_eq!(got["names"], serde_json::json!(["note.txt"]));

    // open_folder takes the path from the list: only the id of something received names one.
    let dir = b.received_dir(got["id"].as_str().unwrap()).unwrap();
    assert_eq!(fs::read(dir.join("note.txt")).unwrap(), b"abc");

    b.clear_history().await.unwrap();
    assert!(b.transfers().unwrap().is_empty());
    assert_eq!(fs::read(dir.join("note.txt")).unwrap(), b"abc");
}

#[tokio::test(flavor = "multi_thread")]
async fn open_folder_takes_the_path_from_the_list() {
    let (a, _b, homes) = paired_apps().await;
    assert_eq!(a.received_dir("00").unwrap_err().code, "usage");
    let file = homes.path().join("sent");
    fs::write(&file, b"abc").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file]).await.unwrap();
    // What this device sent has no folder to open, and no path is accepted as an id.
    assert_eq!(a.received_dir(&id).unwrap_err().code, "usage");
    let path = homes.path().to_str().unwrap();
    assert_eq!(a.received_dir(path).unwrap_err().code, "usage");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forecast_has_phrases() {
    let (a, _b, _homes) = paired_apps().await;
    let destination = a.destinations().unwrap().remove(0);
    let json = serde_json::to_value(&destination).unwrap();
    assert_eq!(json["kind"], "ownDevice");
    assert!(json["lastUsed"].is_u64());
    let forecast = a.forecast(&destination.id, 1000).await.unwrap();
    assert!(!forecast.blocked);
    assert!(!forecast.phrases.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_round_trip_in_camel_case() {
    let (a, _b, _homes) = paired_apps().await;
    let wanted = serde_json::json!({
        "keepHistory": false, "guardian": false, "openLinks": true,
        "copyTexts": true, "openFiles": true,
    });
    let settings: Settings = serde_json::from_value(wanted.clone()).unwrap();
    a.set_settings(settings).await.unwrap();
    assert_eq!(serde_json::to_value(a.settings().unwrap()).unwrap(), wanted);
    a.retire_open_files().await;
    let kept = a.settings().unwrap();
    assert!(!kept.open_files && kept.open_links && kept.copy_texts);
    let diagnostics = serde_json::to_value(a.diagnostics().unwrap()).unwrap();
    assert!(diagnostics["relayConnected"].is_boolean());
    assert_eq!(diagnostics["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test(flavor = "multi_thread")]
async fn add_folder_then_folders_lists_it() {
    let (a, _b, homes) = paired_apps().await;
    let path = homes.path().to_owned();
    let folder = a.add_folder(path, "Photos").await.unwrap();
    assert_eq!(a.folders().unwrap(), std::slice::from_ref(&folder));
    a.remove_folder(&folder.id).await.unwrap();
    assert!(a.folders().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_invite_by_link_is_listed_until_cancelled() {
    let (a, _b, _homes) = paired_apps().await;
    let start = serde_json::json!({
        "kind": "invitePerson", "by": "link", "folder": null, "nameHint": "Ana",
    });
    let start: PairStart = serde_json::from_value(start).unwrap();
    let id = a.pair_start(start).await.unwrap();
    let listed = async {
        loop {
            let all = serde_json::to_value(a.invitations().unwrap()).unwrap();
            if all[0]["id"] == id.as_str() {
                return all;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    };
    let all = tokio::time::timeout(std::time::Duration::from_secs(20), listed)
        .await
        .unwrap();
    assert_eq!(all[0]["nameHint"], "Ana");
    a.pair_cancel(&id).unwrap();
    assert!(a.invitations().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sent_folder_and_a_received_picture_come_from_the_record() {
    let (a, b, homes) = paired_apps().await;
    let file = homes.path().join("dot.png");
    fs::write(&file, b"abc").unwrap();
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, vec![file.clone()]).await.unwrap();
    assert_eq!(a.sent_dir(&id).unwrap(), homes.path());
    received(&b).await;
    // Opening the folder selects the file in it.
    assert_eq!(a.sent_shown(&id).unwrap(), file);
    let dir = b.received_dir(&id).unwrap();
    assert_eq!(b.received_shown(&id).unwrap(), dir.join("dot.png"));
    assert_eq!(b.picture(&id, 0).unwrap(), "data:image/png;base64,YWJj");
    assert_eq!(b.picture(&id, 1).unwrap_err().code, "usage");
    assert_eq!(a.picture(&id, 0).unwrap_err().code, "usage");
    fs::remove_file(file).unwrap();
    assert_eq!(a.sent_dir(&id).unwrap_err().code, "gone");
    assert_eq!(b.sent_dir(&id).unwrap_err().code, "gone");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_picture_of_one_name_is_shown_as_itself() {
    let (a, b, homes) = paired_apps().await;
    let to = a.destinations().unwrap().remove(0).id;
    let file = homes.path().join("dot.png");
    let mut got = Vec::new();
    for bytes in [b"abc", b"xyz"] {
        fs::write(&file, bytes).unwrap();
        let id = a.send_files(&to, vec![file.clone()]).await.unwrap();
        let arrived = async {
            loop {
                let all = b.transfers().unwrap();
                let done = |t: &Value| t["id"] == id.as_str() && t["state"]["kind"] == "delivered";
                if let Some(t) = all.into_iter().find(done) {
                    return t;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let arrived = tokio::time::timeout(Duration::from_mins(1), arrived).await;
        got.push((id, arrived.expect("received within a minute")));
    }
    let [(first, one), (second, two)] = got.as_slice() else {
        unreachable!("two were sent");
    };
    assert_eq!(one["names"], serde_json::json!(["dot.png"]));
    assert_eq!(two["names"], serde_json::json!(["dot (2).png"]));
    assert_eq!(b.picture(first, 0).unwrap(), "data:image/png;base64,YWJj");
    assert_eq!(b.picture(second, 0).unwrap(), "data:image/png;base64,eHl6");
    // The folder opens with the second one selected: the name it was saved under, not the one sent.
    let shown = b.received_shown(second).unwrap();
    assert_eq!(shown.file_name().unwrap(), "dot (2).png");
}

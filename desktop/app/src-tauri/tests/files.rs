//! What the list of the screens shows of files: pictures, the folder of a send or of what arrived, and
//! the destinations.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use common::paired_apps;
use hf_core::api::{Destination as Engine, DestinationKind};
use homeflight_lib::commands::destinations::Destination;
use homeflight_lib::state::AppState;
use serde_json::json;

/// Sends these files of `dir` from `a`, and returns the id once `b` has them all.
async fn delivered(a: &AppState, b: &AppState, dir: &Path, names: &[&str]) -> String {
    let files: Vec<PathBuf> = names.iter().map(|name| dir.join(name)).collect();
    for file in &files {
        fs::write(file, b"abc").unwrap();
    }
    let to = a.destinations().unwrap().remove(0).id;
    let id = a.send_files(&to, files).await.unwrap();
    let arrived = async {
        while !b
            .transfers()
            .unwrap()
            .iter()
            .any(|t| t["id"] == id.as_str() && t["state"]["kind"] == "delivered")
        {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    let arrived = tokio::time::timeout(Duration::from_mins(1), arrived).await;
    arrived.expect("received within a minute");
    id
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_small_picture_that_is_a_file_is_drawn() {
    let (a, b, homes) = paired_apps().await;
    let names = ["a.JPG", "b.jpeg", "c.webp", "d.gif", "e.svg", "f.png"];
    let id = delivered(&a, &b, homes.path(), &names).await;
    let dir = b.received_dir(&id).unwrap();
    for (index, kind) in ["jpeg", "jpeg", "webp", "gif"].iter().enumerate() {
        let url = b.picture(&id, index).unwrap();
        assert_eq!(url, format!("data:image/{kind};base64,YWJj"));
    }
    assert_eq!(b.picture(&id, 4).unwrap_err().code, "usage");

    let picture = dir.join("f.png");
    let file = fs::File::create(&picture).unwrap();
    file.set_len(20 << 20).unwrap();
    assert!(b.picture(&id, 5).is_ok(), "20 MiB is drawn");
    file.set_len((20 << 20) + 1).unwrap();
    assert_eq!(b.picture(&id, 5).unwrap_err().code, "usage");

    // What took the picture's place since it arrived is not followed.
    #[cfg(unix)]
    {
        fs::remove_file(&picture).unwrap();
        let secret = homes.path().join("secret");
        fs::write(&secret, b"abc").unwrap();
        std::os::unix::fs::symlink(secret, &picture).unwrap();
        assert_eq!(b.picture(&id, 5).unwrap_err().code, "usage");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn open_folder_shows_the_first_file_that_is_still_there() {
    let (a, b, homes) = paired_apps().await;
    let id = delivered(&a, &b, homes.path(), &["one", "two"]).await;
    let dir = b.received_dir(&id).unwrap();

    assert_eq!(a.sent_shown(&id).unwrap(), homes.path().join("one"));
    assert_eq!(b.received_shown(&id).unwrap(), dir.join("one"));
    fs::remove_file(homes.path().join("one")).unwrap();
    fs::remove_file(dir.join("one")).unwrap();
    assert_eq!(a.sent_shown(&id).unwrap(), homes.path().join("two"));
    assert_eq!(a.sent_dir(&id).unwrap(), homes.path());
    assert_eq!(b.received_shown(&id).unwrap(), dir.join("two"));
    fs::remove_file(homes.path().join("two")).unwrap();
    fs::remove_file(dir.join("two")).unwrap();
    assert_eq!(a.sent_shown(&id).unwrap_err().code, "gone");
    assert_eq!(b.received_shown(&id).unwrap(), dir);
    fs::remove_dir_all(&dir).unwrap();
    assert_eq!(b.received_shown(&id).unwrap_err().code, "usage");
}

#[test]
fn a_destination_reaches_the_page_as_types_ts_says() {
    let kinds = [
        (DestinationKind::OwnFolder, "ownFolder"),
        (DestinationKind::OwnDevice, "ownDevice"),
        (DestinationKind::Person, "person"),
    ];
    for (kind, name) in kinds {
        for ended in [false, true] {
            let engine = Engine {
                id: "ab/cd".into(),
                kind,
                name: "Study".into(),
                folder: Some("Photos".into()),
                platform: 6,
                last_used: 9,
                ended,
            };
            assert_eq!(
                serde_json::to_value(Destination::from(engine)).unwrap(),
                json!({
                    "id": "ab/cd", "kind": name, "name": "Study", "folder": "Photos",
                    "platform": 6, "lastUsed": 9, "ended": ended,
                })
            );
        }
    }
}

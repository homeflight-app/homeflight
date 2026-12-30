//! `homeflight send` and the start without a window.

#![allow(clippy::unwrap_used)]

mod common;

use std::fs;
use std::path::Path;

use homeflight_lib::background::{
    PAGE_TIME, Pending, Plan, Quitting, carry_out, send_now, shows_window, starts_by_default,
    stays_there, wants_window,
};
use homeflight_lib::cli::{Send, is_id, parse_send};
#[cfg(target_os = "linux")]
use homeflight_lib::commands::inspect_paths;
use homeflight_lib::commands::pairing::PairStart;
use homeflight_lib::state::AppState;
use homeflight_lib::texts::fill;
use homeflight_lib::tray::{
    Action, Line, Standard, action, bar, click_opens, icon_index, in_dock, menu, shown,
};

fn args(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn parse_send_keeps_what_exists_folders_too() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.txt");
    fs::write(&file, b"a").unwrap();
    fs::create_dir(dir.path().join("folder")).unwrap();
    let file = file.to_str().unwrap();

    let found = parse_send(
        &args(&["homeflight", "send", "a.txt", "folder", "missing", file]),
        dir.path(),
    );

    let folder = dir.path().join("folder");
    assert_eq!(found.files, args(&[file, folder.to_str().unwrap()]));
}

#[cfg(target_os = "linux")]
#[test]
fn a_name_that_is_not_text_is_not_left_out_in_silence() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), b"a").unwrap();
    fs::write(dir.path().join(OsStr::from_bytes(b"b\xff.txt")), b"b").unwrap();
    // As the app and the second start of it read their arguments.
    let odd = OsStr::from_bytes(b"b\xff.txt").to_string_lossy();
    let found = parse_send(&args(&["homeflight", "send", "a.txt", &odd]), dir.path());
    assert_eq!(found.files.len(), 2);
    // So the page, which sends all or nothing, says that one cannot be read.
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let seen = runtime.block_on(inspect_paths(found.files));
    assert!(seen[0].readable && !seen[1].readable, "{seen:?}");
}

#[test]
fn parse_ignores_unknown_arguments() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), b"a").unwrap();

    for list in [
        &["homeflight"][..],
        &["homeflight", "a.txt"],
        &["homeflight", "--hidden"],
        &["homeflight", "open", "a.txt"],
        &["homeflight", "--verbose", "send", "a.txt"],
    ] {
        assert_eq!(
            parse_send(&args(list), dir.path()),
            Send::default(),
            "{list:?}"
        );
    }
    assert_eq!(parse_send(&[], Path::new("/")), Send::default());
}

#[test]
fn hidden_start_makes_no_window() {
    assert!(!wants_window(&args(&["homeflight", "--hidden"])));
    assert!(wants_window(&args(&["homeflight"])));
    assert!(wants_window(&args(&["homeflight", "send", "a.txt"])));
}

#[test]
fn pending_files_are_given_once() {
    let pending = Pending::default();
    pending.add(&args(&["/a"]));
    pending.add(&args(&["/b"]));

    assert_eq!(pending.take(), args(&["/a", "/b"]));
    assert!(pending.take().is_empty());
}

#[test]
fn a_development_build_does_not_start_with_the_computer_by_default() {
    assert_eq!(starts_by_default(), !cfg!(debug_assertions));
}

/// `send` with these arguments in a directory that holds `a.txt`.
fn sent(rest: &[&str]) -> (Option<String>, usize) {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("a.txt"), b"a").unwrap();
    let line = [&["homeflight", "send"], rest].concat();
    let found = parse_send(&args(&line), dir.path());
    (found.to, found.files.len())
}

#[test]
fn to_is_parsed_before_the_paths() {
    for id in ["0a1B", "ab12/cd34"] {
        assert_eq!(sent(&["--to", id, "a.txt"]), (Some(id.to_owned()), 1));
    }
}

#[test]
fn a_to_that_is_not_an_id_is_ignored() {
    for id in [
        "",
        "xyz",
        "ab/",
        "/ab",
        "ab/cd/ef",
        "ab cd",
        "ab;id",
        "$(id)",
        "ab\nExec=x",
    ] {
        assert_eq!(sent(&["--to", id, "a.txt"]), (None, 1), "{id:?}");
    }
}

#[test]
fn send_without_to_is_as_before() {
    assert_eq!(sent(&["a.txt", "a.txt"]), (None, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_known_own_destination_is_sent_to_without_asking() {
    let (a, _b, homes) = common::paired_apps().await;
    let file = homes.path().join("a.txt");
    fs::write(&file, b"a").unwrap();
    let files = args(&[file.to_str().unwrap()]);
    let to = a.destinations().unwrap().remove(0).id;
    assert!(is_id(&to), "{to}");

    assert_eq!(send_now(&a, "ab12", &files).await, None);
    // A selection with a folder goes to the window whole, which says so: none of it leaves.
    let folder = tempfile::tempdir().unwrap();
    let mut mixed = files.clone();
    mixed.push(folder.path().to_str().unwrap().to_owned());
    assert_eq!(send_now(&a, &to, &mixed).await, None);
    assert!(a.transfers().unwrap().is_empty());
    assert_eq!(send_now(&a, &to, &files).await.as_deref(), Some("b"));
    assert_eq!(a.transfers().unwrap().len(), 1);
}

/// `homeflight send --to <to> a.txt`, as the app takes it without its window.
async fn from_the_command_line(app: &AppState, dir: &Path, to: &str) -> Option<String> {
    let line = args(&["homeflight", "send", "--to", to, "a.txt"]);
    let send = parse_send(&line, dir);
    send_now(app, &send.to?, &send.files).await
}

#[tokio::test(flavor = "multi_thread")]
#[allow(clippy::expect_used)]
async fn send_to_delivers_to_the_own_device_named() {
    let (a, b, homes) = common::paired_apps().await;
    fs::write(homes.path().join("a.txt"), b"abc").unwrap();
    let to = a.destinations().unwrap().remove(0).id;

    let name = from_the_command_line(&a, homes.path(), &to).await;

    assert_eq!(name.as_deref(), Some("b"));
    let arrived = async {
        loop {
            let all = b.transfers().unwrap();
            if let Some(t) = all.into_iter().find(|t| t["state"]["kind"] == "delivered") {
                return t["id"].as_str().unwrap().to_owned();
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    let arrived = tokio::time::timeout(std::time::Duration::from_mins(1), arrived).await;
    let dir = b.received_dir(&arrived.expect("received within a minute"));
    assert_eq!(fs::read(dir.unwrap().join("a.txt")).unwrap(), b"abc");
}

#[tokio::test(flavor = "multi_thread")]
async fn send_to_a_person_is_left_for_the_send_screen() {
    let invite = serde_json::json!({
        "kind": "invitePerson", "by": "code", "folder": null, "nameHint": "Ana",
    });
    let invite: PairStart = serde_json::from_value(invite).unwrap();
    let pair = common::paired_by(invite).await;
    fs::write(pair.homes.path().join("a.txt"), b"abc").unwrap();
    let to = pair.a.destinations().unwrap().remove(0);
    assert_eq!(to.kind, "person");

    let name = from_the_command_line(&pair.a, pair.homes.path(), &to.id).await;

    assert_eq!(name, None);
    assert!(pair.a.transfers().unwrap().is_empty());
}

#[test]
fn the_tray_menu_has_three_items() {
    let [open, receiving, quit] = menu();

    assert_eq!(open.action, Some(Action::Open));
    assert_eq!(receiving.action, None);
    assert_eq!(quit.action, Some(Action::Quit));
    for entry in [open, receiving, quit] {
        assert_eq!(action(entry.id), entry.action);
        for language in ["en", "es"] {
            assert!(!fill(language, entry.key, &[]).is_empty(), "{language}");
        }
    }
}

#[test]
fn the_tray_does_not_say_it_receives_while_the_engine_is_closed() {
    let keys = |receives, refused| {
        let lines = shown(receives, refused);
        lines.map(|entry| entry.key).collect::<Vec<_>>()
    };
    let all = ["tray.open", "tray.receiving", "settings.quit"];
    assert_eq!(keys(true, false), all);
    let refused = ["tray.open", "home.downloads_refused", "settings.quit"];
    assert_eq!(keys(true, true), refused);
    for refused in [false, true] {
        assert_eq!(keys(false, refused), ["tray.open", "settings.quit"]);
    }
}

#[test]
fn the_macos_menu_bar_has_settings_quit_and_the_edit_keys() {
    let [app, edit, window] = bar();
    let ours: Vec<_> = app
        .1
        .iter()
        .filter_map(|line| match line {
            Line::Ours(entry, keys) => Some((action(entry.id), *keys)),
            _ => None,
        })
        .collect();

    assert_eq!(
        ours,
        [
            (Some(Action::Settings), "CmdOrCtrl+,"),
            (Some(Action::Quit), "CmdOrCtrl+Q"),
        ]
    );
    for standard in [Standard::Copy, Standard::Paste] {
        let there = |line: &Line| matches!(line, Line::System(found, _) if *found == standard);
        assert!(edit.1.iter().any(there), "{standard:?}");
    }
    for (title, lines) in [app, edit, window] {
        let keys = lines.into_iter().filter_map(|line| match line {
            Line::Ours(entry, _) => Some(entry.key),
            Line::System(_, key) => Some(key),
            Line::Separator => None,
        });
        for key in keys.chain([title]) {
            for language in ["en", "es", "fr", "de", "it", "pt", "gl"] {
                assert!(!fill(language, key, &[]).is_empty(), "{language} {key}");
            }
        }
    }
}

#[test]
fn an_order_to_show_settings_is_taken_once() {
    let pending = Pending::default();
    assert!(!pending.take_settings());
    pending.ask_settings();
    assert!(pending.take_settings());
    assert!(!pending.take_settings());
}

// The menu's Quit and the window's call the same `background::quit`; without a display what can
// be tested is that the menu leads there and that only the first call goes on.
#[test]
fn quit_in_the_menu_is_the_quit_of_the_app() {
    let [_, _, quit] = menu();
    let quitting = Quitting::default();

    assert_eq!(action(quit.id), Some(Action::Quit));
    assert!(quitting.first());
    assert!(!quitting.first());
}

#[test]
fn only_releasing_the_left_button_opens_the_window() {
    assert!(click_opens(true, true));
    assert!(!click_opens(true, false));
    assert!(!click_opens(false, true));
}

#[test]
fn the_dock_icon_goes_only_when_the_menu_bar_holds_the_app() {
    assert!(in_dock(true, true));
    assert!(!in_dock(false, true));
    assert!(in_dock(false, false));
}

#[test]
fn a_launch_shows_a_window_unless_it_is_hidden_or_sends_by_itself() {
    let send = |to: Option<&str>, files: &[&str]| Send {
        to: to.map(str::to_owned),
        files: args(files),
    };
    let hidden = args(&["homeflight", "--hidden"]);

    assert!(shows_window(&args(&["homeflight"]), &send(None, &[])));
    assert!(!shows_window(&hidden, &send(None, &[])));
    assert!(shows_window(&hidden, &send(None, &["/a"])));
    assert!(!shows_window(
        &args(&["homeflight"]),
        &send(Some("ab"), &["/a"])
    ));
}

#[test]
fn an_app_on_a_disk_image_is_not_registered_to_start() {
    let installed = "/Applications/Homeflight.app/Contents/MacOS/homeflight";
    let image = "/Volumes/Homeflight/Homeflight.app/Contents/MacOS/homeflight";
    let moved =
        "/private/var/folders/x/AppTranslocation/1/d/Homeflight.app/Contents/MacOS/homeflight";

    assert!(stays_there(Path::new(installed)));
    assert!(!stays_there(Path::new(image)));
    assert!(!stays_there(Path::new(moved)));
}

#[test]
fn the_tray_icon_fits_the_screen_scale() {
    for (scale, index) in [(1.0, 0), (1.25, 1), (1.5, 2), (1.75, 3), (2.0, 3), (3.0, 3)] {
        assert_eq!(icon_index(scale), index, "{scale}");
    }
}

#[test]
fn quit_asks_the_page_first_when_there_is_a_window() {
    assert_eq!(Quitting::default().chosen(true), Plan::AskPage);
}

#[test]
fn quit_without_a_window_is_direct() {
    assert_eq!(Quitting::default().chosen(false), Plan::Now);
}

#[test]
fn a_second_quit_changes_nothing() {
    let quitting = Quitting::default();

    assert_eq!(quitting.chosen(true), Plan::AskPage);
    assert_eq!(quitting.chosen(true), Plan::Nothing);
    assert_eq!(quitting.chosen(false), Plan::Nothing);
    // The page's own `quit` still goes through while it is being waited for.
    assert!(quitting.first());
}

#[tokio::test]
async fn the_page_that_does_not_answer_is_not_waited_for_ever() {
    let (mut asked, mut quit) = (false, false);
    let before = std::time::Instant::now();

    carry_out(Plan::AskPage, || asked = true, async { quit = true }).await;

    assert!(asked && quit);
    assert!(before.elapsed() >= PAGE_TIME);
}

//! The decisions behind the Explorer's "Send to" and the Finder's Quick Action; they run on every
//! system, on temporary directories.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::Path;

use homeflight_lib::integration::send_to::{MAIN, Shortcut, read, shortcuts, sync};
use homeflight_lib::integration::service::{NAME, install, starts};
use homeflight_lib::menus::Entry;
use tempfile::TempDir;

/// A shortcut as `mslnk` writes it: a list of ids, then UTF-16 relative path and arguments.
fn lnk(target: &str, arguments: &str) -> Vec<u8> {
    let mut bytes = vec![0; 0x4c];
    bytes[0] = 0x4c;
    bytes[0x14] = 0x01 | 0x08 | 0x20 | 0x80;
    bytes.extend([4, 0, 9, 9, 0, 0]);
    for text in [format!("./{target}"), arguments.to_owned()] {
        let units: Vec<u16> = text.encode_utf16().collect();
        bytes.extend(u16::try_from(units.len()).unwrap().to_le_bytes());
        bytes.extend(units.into_iter().flat_map(u16::to_le_bytes));
    }
    bytes
}

fn entry(id: &str, label: &str) -> Entry {
    Entry {
        id: id.to_owned(),
        label: label.to_owned(),
    }
}

fn run(dir: &Path, wanted: Option<&[Shortcut]>) {
    sync(dir, "homeflight.exe", wanted, |path, arguments| {
        fs::write(path, lnk("homeflight.exe", arguments))
    });
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn arguments(dir: &Path, file: &str) -> String {
    read(&fs::read(dir.join(file)).unwrap()).unwrap().1
}

#[test]
fn one_shortcut_per_destination_and_the_old_ones_go() {
    let dir = TempDir::new().unwrap();
    let dir = dir.path();
    run(
        dir,
        Some(&shortcuts(&[entry("12", "a"), entry("ab/cd", "b")])),
    );
    assert_eq!(
        names(dir),
        ["Homeflight - a.lnk", "Homeflight - b.lnk", MAIN]
    );
    assert_eq!(arguments(dir, MAIN), "send");
    assert_eq!(arguments(dir, "Homeflight - b.lnk"), "send --to ab/cd");

    // Without the engine the list is not known.
    run(dir, None);
    assert_eq!(names(dir).len(), 3);

    run(dir, Some(&shortcuts(&[entry("34", "b")])));
    assert_eq!(names(dir), ["Homeflight - b.lnk", MAIN]);
    assert_eq!(arguments(dir, "Homeflight - b.lnk"), "send --to 34");
}

#[test]
fn a_foreign_shortcut_is_left_alone() {
    let dir = TempDir::new().unwrap();
    let dir = dir.path();
    let theirs = lnk("notepad.exe", "x");
    for file in [MAIN, "Homeflight - a.lnk", "Homeflight - old.lnk"] {
        fs::write(dir.join(file), &theirs).unwrap();
    }
    // Ours by its target, but not a name Homeflight gives.
    fs::write(dir.join("mine.lnk"), lnk("Homeflight.EXE", "send")).unwrap();
    fs::write(dir.join("Homeflight - junk.lnk"), "junk").unwrap();

    run(dir, Some(&shortcuts(&[entry("12", "a")])));

    assert_eq!(names(dir).len(), 5);
    for file in [MAIN, "Homeflight - a.lnk", "Homeflight - old.lnk"] {
        assert_eq!(fs::read(dir.join(file)).unwrap(), theirs, "{file}");
    }
}

#[test]
fn a_label_stays_one_file_name_in_the_folder() {
    let all = shortcuts(&[
        entry("1", "..\\..\\<a>:\"b|c?*/d\u{7}"),
        entry("2", "Desk"),
        entry("3", "desk"),
        entry("4", "DESK?"),
        entry("5; calc", "x"),
    ]);
    let files: Vec<&str> = all.iter().map(|s| s.file.as_str()).collect();

    assert_eq!(
        files,
        [
            "Homeflight - ....abcd.lnk",
            "Homeflight - Desk.lnk",
            "Homeflight - desk (2).lnk",
            "Homeflight - DESK (3).lnk",
        ]
    );
    let arguments: Vec<&str> = all.iter().map(|s| s.arguments.as_str()).collect();
    assert_eq!(
        arguments,
        ["send --to 1", "send --to 2", "send --to 3", "send --to 4"]
    );
}

#[test]
fn broken_bytes_are_not_a_shortcut() {
    let whole = lnk("homeflight.exe", "send");
    for end in 0..whole.len() - 12 {
        assert_eq!(read(&whole[..end]), None, "{end}");
    }
    let mut huge = whole.clone();
    huge[0x14] = 0x02;
    huge[0x4c..0x50].fill(0xff);
    assert_eq!(read(&huge), None);
}

fn script(services: &Path) -> String {
    let wflow = services.join(NAME).join("Contents/document.wflow");
    let wflow: plist::Value = plist::from_file(wflow).unwrap();
    let action = &wflow.as_dictionary().unwrap()["actions"]
        .as_array()
        .unwrap()[0];
    let action = &action.as_dictionary().unwrap()["action"];
    let parameters = &action.as_dictionary().unwrap()["ActionParameters"];
    let command = &parameters.as_dictionary().unwrap()["COMMAND_STRING"];
    command.as_string().unwrap().to_owned()
}

#[test]
fn the_service_is_installed_once() {
    let services = TempDir::new().unwrap();
    let services = services.path().join("Services");
    install(&services, "/A/Homeflight.app/Contents/MacOS/homeflight").unwrap();
    let info = services.join(NAME).join("Contents/Info.plist");
    let written = fs::metadata(&info).unwrap().modified().unwrap();
    assert!(script(&services).contains(" nohup '/A/Homeflight.app/"));

    install(&services, "/A/Homeflight.app/Contents/MacOS/homeflight").unwrap();
    assert_eq!(fs::metadata(&info).unwrap().modified().unwrap(), written);

    // The app moved.
    install(&services, "/B/homeflight").unwrap();
    assert!(script(&services).contains(" nohup '/B/homeflight' send \"$@\""));
    assert_eq!(names(&services), [NAME]);
}

#[test]
fn an_app_that_will_not_stay_there_writes_no_service() {
    let services = TempDir::new().unwrap();
    let app = "Homeflight.app/Contents/MacOS/homeflight";
    let installed = format!("/Applications/{app}");
    let image = format!("/Volumes/Homeflight/{app}");
    let moved = format!("/private/var/folders/x/T/AppTranslocation/1/d/{app}");

    install(services.path(), &image).unwrap();
    install(services.path(), &moved).unwrap();
    assert!(names(services.path()).is_empty());

    // Nor does it take the place of the one that stays.
    install(services.path(), &installed).unwrap();
    install(services.path(), &image).unwrap();
    assert!(script(services.path()).contains(&format!(" nohup '{installed}'")));
}

#[test]
fn an_agent_of_another_place_does_not_start_the_app() {
    // As `auto-launch` writes it.
    let agent = "<dict>\n  <key>Label</key>\n  <string>Homeflight</string>\n  \
        <key>ProgramArguments</key>\n  <array><string>/A &amp; B/homeflight</string>\
        <string>--hidden</string></array>\n  </dict>";

    assert!(starts(agent, "/A & B/homeflight"));
    assert!(!starts(agent, "/Applications/homeflight"));
    assert!(!starts(agent, "/homeflight"));
}

#[test]
fn a_foreign_service_is_left_alone() {
    let services = TempDir::new().unwrap();
    let contents = services.path().join(NAME).join("Contents");
    fs::create_dir_all(&contents).unwrap();
    fs::write(contents.join("Info.plist"), "<plist/>").unwrap();

    install(services.path(), "/B/homeflight").unwrap();

    assert_eq!(names(&contents), ["Info.plist"]);
    assert_eq!(
        fs::read_to_string(contents.join("Info.plist")).unwrap(),
        "<plist/>"
    );
}

/// The app went to the Trash: its action goes at the first use, and nothing else does.
#[cfg(unix)]
#[test]
fn the_service_of_an_app_that_is_gone_removes_itself() {
    use std::os::unix::fs::PermissionsExt;
    let home = TempDir::new().unwrap();
    let services = home.path().join("Library/Services");
    let (app, told) = (home.path().join("homeflight"), home.path().join("told"));
    fs::create_dir_all(services.join("Other.workflow")).unwrap();
    fs::write(
        &app,
        format!("#!/bin/sh\necho \"$@\" > '{}'\n", told.display()),
    )
    .unwrap();
    fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).unwrap();
    install(&services, app.to_str().unwrap()).unwrap();
    let run = || {
        let mut shell = std::process::Command::new("/bin/sh");
        shell.args(["-c", &script(&services), "sh", "a b"]);
        assert!(shell.env("HOME", home.path()).status().unwrap().success());
    };

    run();
    for _ in 0..100 {
        if fs::read_to_string(&told).is_ok_and(|said| said == "send a b\n") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert_eq!(fs::read_to_string(&told).unwrap(), "send a b\n");
    assert_eq!(names(&services), ["Other.workflow", NAME]);

    fs::remove_file(&app).unwrap();
    run();
    assert_eq!(names(&services), ["Other.workflow"]);
}

#[cfg(unix)]
#[test]
fn the_folder_of_the_app_never_reaches_the_shell_as_code() {
    let services = TempDir::new().unwrap();
    let exe = "/x/a b's $(touch nope) `id` & <c> \"d\"/homeflight";
    install(services.path(), exe).unwrap();
    let command = script(services.path());
    let word = command
        .split_once(" nohup ")
        .and_then(|(_, rest)| rest.split_once(" send \"$@\""))
        .unwrap()
        .0;

    let output = std::process::Command::new("/bin/sh")
        .args(["-c", &format!("printf %s {word}")])
        .current_dir(services.path())
        .output()
        .unwrap();

    assert_eq!(String::from_utf8(output.stdout).unwrap(), exe);
    assert_eq!(names(services.path()), [NAME]);
}

#[test]
fn the_workflow_plist_is_valid_xml() {
    let services = TempDir::new().unwrap();
    install(services.path(), "/a/homeflight").unwrap();
    let contents = services.path().join(NAME).join("Contents");
    for file in ["Info.plist", "document.wflow"] {
        let value: plist::Value = plist::from_file(contents.join(file)).unwrap();
        assert!(value.as_dictionary().is_some(), "{file}");
    }
}

#[cfg(windows)]
#[test]
fn the_shortcut_points_at_this_executable_with_send() {
    let dir = TempDir::new().unwrap();
    let exe = std::env::current_exe().unwrap();
    let path = dir.path().join(MAIN);
    homeflight_lib::integration::shortcut(&exe, &path, "send").unwrap();

    let (target, arguments) = read(&fs::read(path).unwrap()).unwrap();

    let name = exe.file_name().unwrap().to_str().unwrap();
    assert_eq!(target.to_lowercase(), name.to_lowercase());
    assert_eq!(arguments, "send");
}

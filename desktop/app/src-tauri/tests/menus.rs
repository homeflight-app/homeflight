//! The file-manager entries of each destination, written in a temporary home. Linux only: see `labels.rs`.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use homeflight_lib::commands::destinations::Destination;
use homeflight_lib::menus::{Entry, entries, write};
use tempfile::TempDir;

const CONTRACTS: &str = ".local/share/contractor";
const SCRIPTS: &str = ".local/share/nautilus/scripts/Homeflight";
const DOLPHIN: &str = ".local/share/kio/servicemenus/homeflight-to.desktop";

fn destination(id: &str, name: &str) -> Destination {
    Destination {
        id: id.to_owned(),
        kind: "ownDevice",
        name: name.to_owned(),
        folder: None,
        platform: 0,
        last_used: 0,
        ended: false,
    }
}

/// A home with Nautilus and Dolphin.
fn home() -> TempDir {
    let home = TempDir::new().unwrap();
    for dir in ["nautilus", "kio"] {
        fs::create_dir_all(home.path().join(".local/share").join(dir)).unwrap();
    }
    home
}

fn read(home: &Path, path: &str) -> String {
    fs::read_to_string(home.join(path)).unwrap()
}

fn names(home: &Path, dir: &str) -> Vec<String> {
    let found = fs::read_dir(home.join(dir)).into_iter().flatten();
    let mut names: Vec<String> = found
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

fn put(home: &Path, list: &[Destination]) {
    write(home, &entries(list));
}

#[test]
fn one_contract_per_destination_with_its_id() {
    let home = home();
    let mut folder = destination("ab/cd", "Desk");
    folder.folder = Some("Work".to_owned());
    put(home.path(), &[destination("12", "Phone"), folder]);

    assert_eq!(
        read(
            home.path(),
            &format!("{CONTRACTS}/homeflight-to-1.contract")
        ),
        "# written by Homeflight\n[Contractor Entry]\nName=Send to Phone with Homeflight\n\
         Name[es]=Enviar a Phone con Homeflight\n\
         Name[gl]=Enviar a Phone con Homeflight\n\
         Name[fr]=Envoyer à Phone avec Homeflight\n\
         Name[de]=Mit Homeflight an Phone senden\n\
         Name[pt]=Enviar para Phone com o Homeflight\n\
         Name[it]=Invia a Phone con Homeflight\n\
         MimeType=!inode;\nTryExec=homeflight\n\
         Exec=homeflight send --to 12 %F\n"
    );
    let second = read(
        home.path(),
        &format!("{CONTRACTS}/homeflight-to-2.contract"),
    );
    assert!(second.contains("Name=Send to Desk · Work with Homeflight\n"));
    assert!(second.contains("Exec=homeflight send --to ab/cd %F\n"));

    assert_eq!(names(home.path(), SCRIPTS), ["Desk · Work", "Phone"]);
    let script = home.path().join(SCRIPTS).join("Phone");
    let mode = fs::metadata(&script).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o755);
    let script = fs::read_to_string(script).unwrap();
    assert!(script.starts_with("#!/bin/sh\n# written by Homeflight\n"));
    assert!(script.contains("exec homeflight send --to 12 $NAUTILUS"));
    assert!(script.contains("exec homeflight send --to 12 \"$@\""));

    let menu = read(home.path(), DOLPHIN);
    assert!(menu.contains("X-KDE-Submenu=Homeflight\nTryExec=homeflight\nActions=to1;to2;\n"));
    assert!(
        menu.contains(
            "[Desktop Action to2]\nName=Desk · Work\nExec=homeflight send --to ab/cd %F\n"
        )
    );
}

#[test]
fn a_label_cannot_break_the_file() {
    let home = home();
    let name = "..a\nExec=touch /x/[y];\\\r\u{2028}$(id)";
    put(home.path(), &[destination("12", name)]);

    let label = "aExectouch xy$(id)";
    assert_eq!(names(home.path(), SCRIPTS), [label]);
    for file in [
        format!("{CONTRACTS}/homeflight-to-1.contract"),
        format!("{SCRIPTS}/{label}"),
        DOLPHIN.to_owned(),
    ] {
        let text = read(home.path(), &file);
        let commands: Vec<&str> = text
            .lines()
            .map(str::trim_start)
            .filter(|line| line.starts_with("Exec") || line.starts_with("exec"))
            .collect();
        assert!(!commands.is_empty(), "{text}");
        // Nautilus' script looks for the app by itself.
        let gone = ["\nTryExec=homeflight\n", "command -v homeflight"];
        assert!(gone.iter().any(|line| text.contains(line)), "{text}");
        assert!(commands.iter().all(|c| !c.contains("touch")), "{text}");
    }
}

#[test]
fn an_id_that_is_not_hexadecimal_is_never_written() {
    let home = home();
    let bad = Entry {
        id: "1; touch /x".to_owned(),
        label: "a".to_owned(),
    };
    write(home.path(), &[bad]);

    assert!(entries(&[destination("$(id)", "a")]).is_empty());
    assert!(names(home.path(), CONTRACTS).is_empty());
    assert!(names(home.path(), SCRIPTS).is_empty());
    assert!(!home.path().join(DOLPHIN).exists());
}

#[test]
fn a_removed_destination_loses_its_files() {
    let home = home();
    put(
        home.path(),
        &[destination("12", "a"), destination("34", "b")],
    );
    put(home.path(), &[destination("34", "b")]);

    assert_eq!(names(home.path(), CONTRACTS), ["homeflight-to-1.contract"]);
    assert_eq!(names(home.path(), SCRIPTS), ["b"]);
    assert!(!read(home.path(), DOLPHIN).contains("--to 12"));

    put(home.path(), &[]);

    assert!(names(home.path(), CONTRACTS).is_empty());
    assert!(names(home.path(), SCRIPTS).is_empty());
    assert!(!home.path().join(DOLPHIN).exists());
}

#[test]
fn a_file_without_the_marker_is_kept() {
    let home = home();
    let theirs = [
        format!("{CONTRACTS}/homeflight-to-1.contract"),
        format!("{CONTRACTS}/other.contract"),
        format!("{SCRIPTS}/a"),
        format!("{SCRIPTS}/mine"),
    ];
    for file in &theirs {
        let path = home.path().join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "mine").unwrap();
    }

    put(home.path(), &[destination("12", "a")]);
    put(home.path(), &[]);

    for file in &theirs {
        assert_eq!(read(home.path(), file), "mine", "{file}");
    }
}

#[test]
fn no_nautilus_directory_writes_no_script() {
    let home = TempDir::new().unwrap();
    put(home.path(), &[destination("12", "a")]);

    assert_eq!(names(home.path(), ".local/share"), ["contractor"]);
}

#[test]
fn thirteen_destinations_write_twelve() {
    let home = home();
    let all: Vec<Destination> = (0..13)
        .map(|n| destination(&format!("{n:02}"), &format!("d{n}")))
        .collect();
    put(home.path(), &all);

    assert_eq!(names(home.path(), CONTRACTS).len(), 12);
    assert_eq!(names(home.path(), SCRIPTS).len(), 12);
    assert!(!read(home.path(), DOLPHIN).contains("d12"));
}

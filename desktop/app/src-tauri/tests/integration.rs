//! The Nautilus script written for the user at the first start.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use homeflight_lib::integration::nautilus_script;
use tempfile::TempDir;

fn script(home: &Path) -> PathBuf {
    home.join(".local/share/nautilus/scripts/Send with Homeflight")
}

fn home_with_nautilus() -> TempDir {
    let home = TempDir::new().unwrap();
    fs::create_dir_all(home.path().join(".local/share/nautilus")).unwrap();
    home
}

#[test]
fn the_nautilus_script_is_written_once() {
    let home = home_with_nautilus();
    nautilus_script(home.path()).unwrap();
    let path = script(home.path());
    let written = fs::read(&path).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert!(
        String::from_utf8(written.clone())
            .unwrap()
            .contains("exec homeflight send")
    );

    nautilus_script(home.path()).unwrap();

    assert_eq!(fs::read(&path).unwrap(), written);
    assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
}

#[test]
fn a_foreign_script_with_the_same_name_is_left_alone() {
    let home = home_with_nautilus();
    let path = script(home.path());
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let theirs = "#!/bin/sh\nexec echo mine\n";
    fs::write(&path, theirs).unwrap();

    nautilus_script(home.path()).unwrap();

    assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
}

#[test]
fn nothing_is_written_without_nautilus() {
    let home = TempDir::new().unwrap();

    nautilus_script(home.path()).unwrap();

    assert!(!home.path().join(".local/share").exists());
}

/// What `homeflight` receives from the script, with this selection in the variable and `given`
/// as the script's arguments.
fn received(selected: &str, given: &[&str]) -> Vec<String> {
    let home = home_with_nautilus();
    nautilus_script(home.path()).unwrap();
    let bin = TempDir::new().unwrap();
    let record = home.path().join("args");
    let fake = bin.path().join("homeflight");
    fs::write(
        &fake,
        format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n",
            record.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    // A `*` in a name must not expand to what is here.
    fs::write(home.path().join("x1"), b"").unwrap();

    let status = Command::new(script(home.path()))
        .current_dir(home.path())
        .env(
            "PATH",
            format!(
                "{}:{}",
                bin.path().display(),
                std::env::var("PATH").unwrap_or_default()
            ),
        )
        .env("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS", selected)
        .args(given)
        .status()
        .unwrap();

    assert!(status.success());
    let args = fs::read_to_string(&record).unwrap();
    args.lines().map(str::to_owned).collect()
}

#[test]
fn a_selection_given_both_ways_arrives_once() {
    // Nautilus ends the variable with a line break.
    let args = received("/home/me/a b.txt\n/home/me/x*\n", &["a b.txt", "x*"]);

    assert_eq!(args, ["send", "/home/me/a b.txt", "/home/me/x*"]);
}

#[test]
fn an_empty_variable_uses_the_arguments() {
    let args = received("", &["a b.txt", "x*"]);

    assert_eq!(args, ["send", "a b.txt", "x*"]);
}

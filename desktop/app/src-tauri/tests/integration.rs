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

/// What `homeflight` receives from the script in the folder `at` of a home, with this selection in the variables
/// and `given` as the script's arguments; nothing when it is not called. `{home}` in the result is the home.
fn received(at: &str, paths: &str, uris: &str, given: &[&str]) -> Vec<String> {
    let home = home_with_nautilus();
    nautilus_script(home.path()).unwrap();
    let bin = TempDir::new().unwrap();
    let record = home.path().join("args");
    let fake = bin.path().join("homeflight");
    let print = format!(
        "#!/bin/sh\nprintf '%s\\0' \"$@\" > '{}'\n",
        record.display()
    );
    fs::write(&fake, print).unwrap();
    fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
    let dir = home.path().join(at);
    fs::create_dir_all(&dir).unwrap();
    // A `*` in a name must not expand to what is here.
    fs::write(dir.join("x1"), b"").unwrap();

    let path = std::env::var("PATH").unwrap_or_default();
    Command::new(script(home.path()))
        .current_dir(&dir)
        .env("PATH", format!("{}:{path}", bin.path().display()))
        .env("NAUTILUS_SCRIPT_SELECTED_FILE_PATHS", paths)
        .env("NAUTILUS_SCRIPT_SELECTED_URIS", uris)
        .args(given)
        .status()
        .unwrap();

    let args = fs::read_to_string(&record).unwrap_or_default();
    let real = fs::canonicalize(home.path()).unwrap();
    args.split_terminator('\0')
        .map(|arg| arg.replace(real.to_str().unwrap(), "{home}"))
        .collect()
}

#[test]
fn a_selection_given_both_ways_arrives_once() {
    // Nautilus ends the variable with a line break.
    let paths = "/home/me/a b.txt\n/home/me/x*\n";
    let args = received("", paths, "", &["a b.txt", "/home/me/x*", "--to"]);

    assert_eq!(
        args,
        ["send", "{home}/a b.txt", "/home/me/x*", "{home}/--to"]
    );
}

#[test]
fn a_line_break_in_a_folders_name_does_not_send_another_file() {
    // The variable reads as two files, `/tmp/a` and `/etc/passwd`.
    let (paths, uris) = ("/tmp/a\n/etc/passwd\n", "file:///tmp/a%0A/etc/passwd\n");

    let args = received("a\n/etc", paths, uris, &["passwd"]);
    assert_eq!(args, ["send", "{home}/a\n/etc/passwd"]);
    assert!(received("", paths, uris, &[]).is_empty());
}

#[test]
fn without_arguments_the_variable_is_used() {
    let args = received("", "/home/me/a b.txt\n/home/me/x*\n", "", &[]);

    assert_eq!(args, ["send", "/home/me/a b.txt", "/home/me/x*"]);
}

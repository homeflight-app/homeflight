//! What is left in a home after `dpkg -r` does no harm, and the one who uninstalls gets it removed.
#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

use homeflight_lib::background::shows_window;
use homeflight_lib::cli::parse_send;
use homeflight_lib::integration::{harden_autostart, nautilus_script};
use tempfile::TempDir;

const ENTRY: &str = ".config/autostart/Homeflight.desktop";
const MARKER: &str = ".local/share/app.homeflight.desktop/autostart-set";
const SCRIPT: &str = ".local/share/nautilus/scripts/Send with Homeflight";

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// As the autostart plugin writes it: no newline at the end.
const PLUGIN: &str = "[Desktop Entry]\nExec=/usr/bin/homeflight --hidden\nTerminal=false";

#[test]
fn the_session_skips_the_entry_once_the_app_is_gone() {
    let config = TempDir::new().unwrap();
    let entry = config.path().join("autostart/Homeflight.desktop");
    put(&entry, PLUGIN);
    for _ in 0..2 {
        harden_autostart(config.path(), Path::new("/usr/bin/homeflight"));
    }
    let text = fs::read_to_string(&entry).unwrap();
    assert_eq!(text, format!("{PLUGIN}\nTryExec=/usr/bin/homeflight\n"));
    // No entry: none is made.
    fs::remove_file(&entry).unwrap();
    harden_autostart(config.path(), Path::new("/usr/bin/homeflight"));
    assert!(!entry.exists());
}

#[test]
fn the_nautilus_script_says_nothing_once_the_app_is_gone() {
    let home = TempDir::new().unwrap();
    fs::create_dir_all(home.path().join(".local/share/nautilus")).unwrap();
    nautilus_script(home.path()).unwrap();
    let empty = TempDir::new().unwrap();
    let ran = Command::new("/bin/sh")
        .arg(home.path().join(SCRIPT))
        .arg("a.jpg")
        .env_clear()
        .env("PATH", empty.path())
        .output()
        .unwrap();
    assert!(ran.status.success() && ran.stderr.is_empty(), "{ran:?}");
}

/// Runs the package's `postrm` with `getent` and `runuser` of the test.
fn uninstall(action: &str, who: Option<(&str, &str)>, home: &Path) {
    let bin = TempDir::new().unwrap();
    let tool = |name: &str, body: String| {
        let path = bin.path().join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    };
    // One of the system's too, which has the same home here and is never touched.
    let line = |user, uid| format!("{user}:x:{uid}:{uid}::{}:/bin/sh", home.display());
    let (ana, system) = (line("ana", 1000), line("daemon", 1));
    let body = "case \"$2\" in ana | 1000) echo \"$A\" ;; '') echo \"$D\"; echo \"$A\" ;; esac";
    tool("getent", format!("A='{ana}'\nD='{system}'\n{body}"));
    // `runuser -u ana -- command…`
    tool(
        "runuser",
        "[ \"$2\" = ana ] || exit 1\nshift 3\nexec \"$@\"".to_owned(),
    );
    let mut run = Command::new("/bin/sh");
    run.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/linux/postrm"))
        .arg(action)
        .env_remove("SUDO_USER")
        .env_remove("PKEXEC_UID")
        .env("PATH", format!("{}:/usr/bin:/bin", bin.path().display()));
    if let Some((name, user)) = who {
        run.env(name, user);
    }
    assert!(run.status().unwrap().success());
}

fn used(home: &Path) -> [std::path::PathBuf; 5] {
    let ours = "# written by Homeflight\n";
    let paths = [
        ENTRY,
        MARKER,
        SCRIPT,
        ".local/share/contractor/homeflight-to-1.contract",
        ".local/share/kio/servicemenus/homeflight-to.desktop",
    ]
    .map(|p| home.join(p));
    put(&paths[0], PLUGIN);
    put(&paths[1], "");
    put(&paths[2], &format!("#!/bin/sh\n{ours}"));
    put(&paths[3], ours);
    put(&paths[4], ours);
    paths
}

#[test]
fn uninstalling_removes_what_is_ours_from_the_home_of_who_does_it() {
    let home = TempDir::new().unwrap();
    let paths = used(home.path());
    // A script of the user's own stays.
    let own = home
        .path()
        .join(".local/share/nautilus/scripts/Homeflight/mine");
    put(&own, "#!/bin/sh\necho mine\n");
    for keeps in [
        ("upgrade", Some(("SUDO_USER", "ana"))),
        ("remove", Some(("SUDO_USER", "eve"))),
        // An upgrade, as rpm tells it: one version stays.
        ("1", None),
    ] {
        uninstall(keeps.0, keeps.1, home.path());
        assert!(paths.iter().all(|p| p.exists()), "{keeps:?}");
    }
    // `sudo`, `pkexec`, and a software centre or a shell of root, which say nobody.
    for who in [
        Some(("SUDO_USER", "ana")),
        Some(("PKEXEC_UID", "1000")),
        Some(("SUDO_USER", "root")),
        None,
    ] {
        used(home.path());
        uninstall("remove", who, home.path());
        assert!(paths.iter().all(|p| !p.exists()), "{who:?}: {paths:?}");
    }
    // As rpm tells it: no version stays.
    used(home.path());
    uninstall("0", None, home.path());
    assert!(paths.iter().all(|p| !p.exists()), "rpm: {paths:?}");
    assert!(own.exists());
}

#[test]
fn removing_the_package_asks_the_app_to_quit_and_an_upgrade_does_not() {
    let script = include_str!("../linux/prerm");
    // The app is a copy of `sleep` here, and only its place is another.
    let place = TempDir::new_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let exe = place.path().join("homeflight");
    fs::copy("/usr/bin/sleep", &exe).unwrap();
    let script = script.replace("/usr/bin/homeflight", exe.to_str().unwrap());
    let run = |action: &str| {
        let mut ran = Command::new("/bin/sh");
        ran.args(["-c", &script, "prerm", action]);
        ran.status().unwrap().success()
    };
    assert!(run("remove"), "none is running");
    let mut app = Command::new(&exe).arg("60").spawn().unwrap();
    assert!(run("upgrade") && run("1"));
    assert!(app.try_wait().unwrap().is_none());
    // Its parent is this test: it must be waited for, or it would still be there for the script.
    let ended = std::thread::spawn(move || app.wait().unwrap());
    // Also one whose file an upgrade replaced.
    fs::remove_file(&exe).unwrap();
    assert!(run("remove"));
    assert!(ended.join().unwrap().code().is_none(), "ended by a signal");
    // As rpm tells it.
    fs::copy("/usr/bin/sleep", &exe).unwrap();
    let mut app = Command::new(&exe).arg("60").spawn().unwrap();
    let ended = std::thread::spawn(move || app.wait().unwrap());
    assert!(run("0"));
    assert!(ended.join().unwrap().code().is_none(), "ended by a signal");
}

#[test]
fn open_with_homeflight_sends_the_files() {
    let entry = include_str!("../linux/app.homeflight.desktop.desktop");
    let line = entry.lines().find_map(|line| line.strip_prefix("Exec="));
    let args = |files: &[&str]| -> Vec<String> {
        let words = line.unwrap().split(' ').filter(|word| *word != "%F");
        words
            .chain(files.iter().copied())
            .map(str::to_owned)
            .collect()
    };
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml");
    assert_eq!(parse_send(&args(&[file]), Path::new("/")).files, [file]);
    // From the menu, with none: the window.
    let none = parse_send(&args(&[]), Path::new("/"));
    assert!(none.files.is_empty() && shows_window(&args(&[]), &none));
}

//! The pure part of the package detection; it runs on every system.

#![allow(clippy::unwrap_used)]

use homeflight_lib::background::HIDDEN;
use homeflight_lib::package::packaged_in;

#[test]
fn an_msix_runs_from_windows_apps() {
    assert!(packaged_in(
        r"C:\Program Files\WindowsApps\Homeflight.Placeholder_0.0.0.0_x64__abc\homeflight.exe"
    ));
    assert!(packaged_in(
        "C:/Program Files/WindowsApps/Homeflight.Placeholder/homeflight.exe"
    ));
    assert!(packaged_in(
        r"c:\program files\windowsapps\Homeflight.Placeholder\homeflight.exe"
    ));
}

#[test]
fn an_nsis_install_and_a_build_tree_are_not_packages() {
    assert!(!packaged_in(
        r"C:\Users\ana\AppData\Local\Homeflight\homeflight.exe"
    ));
    assert!(!packaged_in(
        r"C:\Users\ana\work\homeflight\target\release\homeflight.exe"
    ));
    assert!(!packaged_in("/home/ana/work/target/release/homeflight"));
    assert!(!packaged_in(r"C:\Program Files\Homeflight\WindowsApps.exe"));
}

#[test]
fn the_package_starts_with_the_session_without_a_window() {
    let manifest = include_str!("../windows/AppxManifest.xml");
    let (_, task) = manifest.split_once("windows.startupTask").unwrap();
    let (task, _) = task.split_once('>').unwrap();
    assert!(
        task.contains(&format!("uap10:Parameters=\"{HIDDEN}\"")),
        "{task}"
    );
    assert!(manifest.contains("xmlns:uap10="));
}

#[test]
fn the_store_package_declares_the_languages_of_the_app() {
    let manifest = include_str!("../windows/AppxManifest.xml");
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../i18n");
    let mut codes = 0;
    for file in std::fs::read_dir(dir).unwrap() {
        let path = file.unwrap().path();
        if path.extension().is_some_and(|e| e == "json") {
            let code = path.file_stem().unwrap().to_str().unwrap();
            let declared = format!("Resource Language=\"{code}");
            assert!(manifest.contains(&declared), "{code}");
            codes += 1;
        }
    }
    assert_eq!(manifest.matches("<Resource Language=").count(), codes);
}

#[test]
fn only_packages_that_carry_all_their_files_are_built() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let targets = &config["bundle"]["targets"];
    assert_eq!(targets, &serde_json::json!(["deb", "nsis", "app", "dmg"]));
    let deb = &config["bundle"]["linux"]["deb"];
    assert_eq!(deb["preRemoveScript"], "linux/prerm");
    let depends = deb["depends"].to_string();
    // The manager alone is a window: it brings no keyring.
    assert!(!depends.contains("kwalletmanager"), "{depends}");
}

#[test]
fn the_rpm_and_the_arch_package_have_what_the_deb_has() {
    let config: serde_json::Value =
        serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
    let (deb, rpm) = (
        &config["bundle"]["linux"]["deb"],
        &config["bundle"]["linux"]["rpm"],
    );
    for script in ["preRemoveScript", "postRemoveScript"] {
        assert_eq!(deb[script], rpm[script]);
    }
    // Each one says in its own way where the menu entry comes from; without it tauri writes one of its own.
    let entry = "/usr/share/applications/Homeflight.desktop";
    assert_eq!(rpm["desktopTemplate"], deb["files"][entry]);
    let sources = |package: &serde_json::Value| {
        let files = package["files"].as_object().unwrap().iter();
        let mut from: Vec<_> = files
            .filter(|(to, _)| *to != entry)
            .map(|(_, from)| from.to_string())
            .collect();
        from.sort();
        from
    };
    assert_eq!(sources(deb), sources(rpm));
    let depends = rpm["depends"].to_string();
    // In openSUSE `kf6-kwallet` is only a library: the program is what counts.
    assert!(!depends.contains("kf6-kwallet"), "{depends}");
    assert!(depends.contains("/usr/bin/kwalletd6"), "{depends}");
    let arch = include_str!("../linux/arch/homeflight.install");
    assert!(arch.contains("prerm remove") && arch.contains("postrm remove"));
}

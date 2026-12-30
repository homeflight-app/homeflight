//! Build script: generates the Tauri context, capabilities and ACL for the app, and the list of
//! the catalogues of `i18n/`.

use std::env;
use std::fmt::Write as _;
use std::fs;
use std::io;
use std::path::PathBuf;

fn main() -> io::Result<()> {
    catalogues()?;
    tauri_build::build();
    Ok(())
}

/// `catalogues.rs`: `(code, text)` of every `i18n/<code>.json`.
fn catalogues() -> io::Result<()> {
    let missing = |_| io::Error::from(io::ErrorKind::NotFound);
    let manifest = PathBuf::from(env::var("CARGO_MANIFEST_DIR").map_err(missing)?);
    let dir = manifest.join("../../../i18n");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files = Vec::new();
    for found in fs::read_dir(&dir)? {
        let path = found?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            files.push(path);
        }
    }
    files.sort();
    let mut list = String::from("&[\n");
    for path in files {
        let code = path.file_stem().and_then(|stem| stem.to_str());
        let code = code.unwrap_or_default();
        let file = path.display();
        // Writing into a `String` cannot fail.
        let _ = writeln!(list, "    ({code:?}, include_str!(r#\"{file}\"#)),");
    }
    list.push_str("]\n");
    let out = PathBuf::from(env::var("OUT_DIR").map_err(missing)?);
    fs::write(out.join("catalogues.rs"), list)
}

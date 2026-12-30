//! `hf-push keys`: the box key, the push-key signing key and the signed key list (wire.md §11.1).
#![cfg(unix)] // Looks at the permissions of the files; the server runs on Unix.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{SystemTime, UNIX_EPOCH};

use hf_crypto::push::PushSecret;
use hf_crypto::verify::push_keys;
use hf_proto::common::PublicKey;
use hf_proto::push::SignedPushKeys;

/// The age crate's own test identity and its `age1...` recipient.
const AGE_SECRET: &str =
    "AGE-SECRET-KEY-1GQ9778VQXMMJVE8SK7J6VT8UJ4HDQAJUVSFCWCM02D8GEWQ72PVQ2Y5J33";
const AGE_RECIPIENT: &str = "age1t7rxyev2z3rw82stdlrrepyc39nvn86l5078zqkf5uasdy86jp6svpy7pa";
const AGE_PUBLIC_HEX: &str = "5f8662658a1446e3aa0b6fc63c84988966c99f5fa3fc7102c9a73b0690fa9075";

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hf-push-keys-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn keys(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_hf-push"))
        .arg("keys")
        .args(args)
        .output()
        .unwrap()
}

fn stdout_of(args: &[&str]) -> String {
    let out = keys(args);
    assert!(
        out.status.success(),
        "hf-push keys {args:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn new_signer(dir: &Path, name: &str) -> (PathBuf, PublicKey) {
    let path = dir.join(name);
    let hex = stdout_of(&["new-signer", "--out", path.to_str().unwrap()]);
    let public = hex::decode(&hex).unwrap().try_into().unwrap();
    (path, public)
}

/// A new box key in `dir`/`name`, and the public key in hex that `new-box` printed.
fn new_box(dir: &Path, name: &str) -> (PathBuf, String) {
    let path = dir.join(name);
    let hex = stdout_of(&["new-box", "--out", path.to_str().unwrap()]);
    (path, hex)
}

fn sign(signer: &Path, public_hex: &[&str], valid_days: u64) -> String {
    let mut args = vec!["sign", "--signer", signer.to_str().unwrap()];
    for hex in public_hex {
        args.push("--key");
        args.push(hex);
    }
    let days = valid_days.to_string();
    args.extend(["--valid-days", &days]);
    stdout_of(&args)
}

fn decode(hex_text: &str) -> SignedPushKeys {
    SignedPushKeys::decode(&hex::decode(hex_text).unwrap()).unwrap()
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn mode(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

fn box_recipient(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap();
    PushSecret::from_secret(1, text.trim()).unwrap().recipient()
}

#[test]
fn a_signed_list_verifies_with_the_signers_public_key() {
    let dir = scratch("verifies");
    let (signer, signer_public) = new_signer(&dir, "signer");
    assert_eq!(mode(&signer), 0o600, "the signer file is private");
    let (box_file, box_public) = new_box(&dir, "push_key_1");
    assert_eq!(mode(&box_file), 0o600, "the box secret is private");

    let hex = sign(&signer, &[&box_public], 365);
    let list = decode(&hex);
    let keys = push_keys(list, &signer_public, 0).unwrap();
    assert_eq!(keys.keys.len(), 1);
    assert_eq!(keys.keys[0].key_id, 1);
    assert_eq!(keys.keys[0].recipient, box_recipient(&box_file));
    assert!(keys.issued <= now() && now() - keys.issued < 60);
    assert_eq!(keys.keys[0].not_after, keys.issued + 365 * 86_400);

    // The hex printed by `new-box` is the raw key of a known age recipient, and back.
    let hex = sign(&signer, &[AGE_PUBLIC_HEX], 30);
    let keys = push_keys(decode(&hex), &signer_public, 0).unwrap();
    assert_eq!(keys.keys[0].recipient, AGE_RECIPIENT);
    let age_secret = PushSecret::from_secret(1, AGE_SECRET).unwrap();
    assert_eq!(age_secret.recipient(), AGE_RECIPIENT);

    // Two keys, in the order given: ids 1 and 2.
    let (old_file, old_public) = new_box(&dir, "push_key_old");
    let (new_file, new_public) = new_box(&dir, "push_key_new");
    let hex = sign(&signer, &[&old_public, &new_public], 60);
    let keys = push_keys(decode(&hex), &signer_public, 0).unwrap();
    let ids: Vec<u64> = keys.keys.iter().map(|k| k.key_id).collect();
    assert_eq!(ids, [1, 2]);
    assert_eq!(keys.keys[0].recipient, box_recipient(&old_file));
    assert_eq!(keys.keys[1].recipient, box_recipient(&new_file));
    assert!(
        keys.keys
            .iter()
            .all(|k| k.not_after == keys.issued + 60 * 86_400)
    );
}

#[test]
fn a_list_signed_by_another_key_is_refused() {
    let dir = scratch("refused");
    let (signer, signer_public) = new_signer(&dir, "signer");
    let (_other, other_public) = new_signer(&dir, "other");
    let (_box, box_public) = new_box(&dir, "box");
    let hex = sign(&signer, &[&box_public], 365);
    let list = decode(&hex);
    assert!(push_keys(list.clone(), &signer_public, 0).is_ok());
    assert!(push_keys(list, &other_public, 0).is_err());
}

#[test]
fn the_relay_config_accepts_the_hex() {
    let dir = scratch("relay");
    let (signer, signer_public) = new_signer(&dir, "signer");
    let (_box, box_public) = new_box(&dir, "box");
    let hex = sign(&signer, &[&box_public], 365);
    let toml = format!(
        "dev = false\norigin = \"https://relay.example.org\"\ndirect = true\n\
         push_keys_hex = \"{hex}\"\n"
    );
    let config = hf_relay::config::Config::load(&toml, Vec::<(String, String)>::new()).unwrap();
    let keys = hf_relay::keys::Keys::new(&config, now()).unwrap();
    let caps = hf_proto::relay::Capabilities::decode(&keys.capabilities).unwrap();
    let verified = push_keys(caps.push_keys, &signer_public, 0).unwrap();
    assert_eq!(verified.keys.len(), 1);
}

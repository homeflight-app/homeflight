//! The binary starts in dev mode from the example configuration, and production refuses without keys.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use hf_push::config::{Config, KeyFile};

#[path = "support/tls.rs"]
mod provider;

#[test]
fn example_is_valid_dev_config_and_builds() {
    provider::install();
    let example = include_str!("../hf-push.example.toml");
    let config = Config::load(example).unwrap();
    assert!(config.dev);
    let built = hf_push::build(&config).unwrap();
    assert!(built.dev_recipient.is_some_and(|r| r.starts_with("age1")));
    assert!(built.auth.is_none());
}

const KEYS: &str = "[[keys]]\nid = 1\nfile = \"k\"\n";
const APNS: &str =
    "[apns]\nkey_file = \"p\"\nkey_id = \"k\"\nteam_id = \"t\"\ntopics = [\"app\"]\n";
const SECRET: &str = "relay_secret_file = \"s\"\n";

#[test]
fn production_refuses_without_keys_or_credentials_or_with_overrides() {
    assert!(Config::load("").is_err());
    assert!(Config::load(&format!("{SECRET}{KEYS}")).is_err());
    assert!(Config::load(&format!("{SECRET}{KEYS}{APNS}")).is_ok());
    let over = format!("{SECRET}{KEYS}{APNS}production_url = \"http://x\"\n");
    assert!(Config::load(&over).is_err());
    let no_topic = APNS.replace("[\"app\"]", "[]");
    assert!(
        Config::load(&format!("{SECRET}{KEYS}{no_topic}")).is_err(),
        "a key with no topic"
    );
    let twice = format!("dev = true\n{KEYS}{KEYS}");
    assert!(Config::load(&twice).is_err(), "duplicate key id");
}

#[test]
fn production_refuses_to_start_without_a_provider() {
    let no_box = Config {
        relay_secret_file: Some("s".into()),
        ..Config::default()
    };
    assert!(
        hf_push::build(&no_box).err().unwrap().contains("[[keys]]"),
        "box secret"
    );
    let no_secret = Config {
        keys: vec![KeyFile {
            id: 1,
            file: "k".into(),
        }],
        ..Config::default()
    };
    assert!(
        hf_push::build(&no_secret)
            .err()
            .unwrap()
            .contains("relay_secret_file"),
        "shared secret"
    );
    let no_provider = Config {
        keys: vec![KeyFile {
            id: 1,
            file: "k".into(),
        }],
        relay_secret_file: Some("s".into()),
        ..Config::default()
    };
    assert!(
        hf_push::build(&no_provider)
            .err()
            .unwrap()
            .contains("[apns]"),
        "neither provider"
    );
}

#[test]
fn production_needs_the_relay_secret_and_a_loopback_listen_unless_allowed() {
    assert!(Config::load(&format!("{KEYS}{APNS}")).is_err(), "no secret");
    let remote = format!("listen = \"0.0.0.0:8081\"\n{SECRET}{KEYS}{APNS}");
    assert!(Config::load(&remote).is_err());
    let allowed = format!("allow_remote_listen = true\n{remote}");
    assert!(Config::load(&allowed).is_ok());
}

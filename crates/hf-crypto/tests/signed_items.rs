//! Every signed item in `spec/vectors/` (top-level `cbor` and `parts`) verifies with the domain and key
//! wire.md names for its type when its vector is accepted; rejected vectors whose error is a signature,
//! credential or size error fail with that error.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::Error;
use serde_json::Value;
use support::items::{Authorities, NOW, authorities, verify_item};
use support::{accept, load, unhex};

const FILES: [&str; 13] = [
    "chunks",
    "common",
    "contacts",
    "envelope-header",
    "limits",
    "manifest",
    "pairing",
    "padme",
    "pow",
    "relay-api",
    "resend",
    "signatures",
    "wake-token",
];

/// Errors a signed item's own check gives; other rejects are about something else in the vector.
const ITEM_ERRORS: [&str; 2] = ["bad-request", "critical-unknown"];

/// Checks the top-level item of `v` against its expectation; whether it is a signed item.
fn check_top(v: &Value, name: &str, keys: &Authorities, now: u64) -> bool {
    let (Some(rule), Some(hex)) = (v["cddl"].as_str(), v["cbor"].as_str()) else {
        return false;
    };
    let Some(result) = verify_item(rule, &hex::decode(hex).unwrap(), keys, now) else {
        return false;
    };
    let error = v["error"].as_str().unwrap_or_default();
    if name == "age-recipient-at-limit" {
        // A decoder limit: the recipient is padded with 'a' to 4096 bytes, so it decodes but is not an
        // `age::pq` recipient, which the verifier refuses (§3.2 rule 3).
        assert_eq!(result, Err(Error::Rejected), "{name}");
    } else if accept(v) {
        assert_eq!(result, Ok(()), "{name}");
    } else if ITEM_ERRORS.contains(&error) {
        assert_eq!(result.map_err(Error::name), Err(error), "{name}");
    }
    true
}

fn check(v: &Value) -> usize {
    let name = v["name"].as_str().unwrap();
    let now = v["inputs"]["now"].as_u64().unwrap_or(NOW);
    let keys = authorities();
    let mut checked = usize::from(check_top(v, name, &keys, now));
    for part in v["parts"].as_array().into_iter().flatten() {
        let rule = part["cddl"].as_str().unwrap();
        if accept(v)
            && let Some(result) = verify_item(rule, &unhex(&part["cbor"]), &keys, now)
        {
            assert_eq!(result, Ok(()), "{name}: part {rule}");
            checked += 1;
        }
    }
    checked
}

#[test]
fn every_signed_item_verifies() {
    let mut total = 0;
    for file in FILES {
        for v in load(file) {
            total += check(&v);
        }
    }
    assert!(total > 40, "only {total} signed items checked");
}

//! The mark a received file carries that says it came from outside, through the public interface.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use hf_core::origin_mark::mark;

#[cfg(windows)]
#[test]
fn a_received_file_has_zone_3() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("received.bin");
    fs::write(&path, b"test data").unwrap();
    mark(&path).unwrap();
    let mut stream = path.as_os_str().to_os_string();
    stream.push(":Zone.Identifier");
    assert_eq!(fs::read(stream).unwrap(), b"[ZoneTransfer]\r\nZoneId=3\r\n");
    assert_eq!(fs::read(&path).unwrap(), b"test data");
}

#[cfg(target_os = "macos")]
#[test]
fn a_received_file_is_quarantined() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("received.bin");
    fs::write(&path, b"test data").unwrap();
    mark(&path).unwrap();
    let value = xattr::get(&path, "com.apple.quarantine").unwrap().unwrap();
    let value = String::from_utf8(value).unwrap();
    let mut parts = value.split(';');
    assert_eq!(parts.next(), Some("0083"));
    let secs = parts.next().unwrap();
    assert!(u64::from_str_radix(secs, 16).unwrap() > 0, "{secs}");
    assert_eq!(parts.next(), Some("Homeflight"));
    assert!(value.ends_with(';'), "{value}");
    assert_eq!(fs::read(&path).unwrap(), b"test data");
}

#[cfg(target_os = "linux")]
#[test]
fn marking_is_a_no_op() {
    let tmp = tempfile::TempDir::new().unwrap();
    let path = tmp.path().join("received.bin");
    fs::write(&path, b"test data").unwrap();
    mark(&path).unwrap();
    assert_eq!(fs::read(&path).unwrap(), b"test data");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

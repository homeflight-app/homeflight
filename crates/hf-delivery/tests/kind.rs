//! Table tests of `classify`: one row per kind of file.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_delivery::{FileKind, classify};

const JPEG: &[u8] = &[0xFF, 0xD8, 0xFF, 0xE0];
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
const GIF: &[u8] = b"GIF89a";
const WEBP: &[u8] = b"RIFF\x10\x00\x00\x00WEBPVP8 ";
const HEIC: &[u8] = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const MP4: &[u8] = b"\x00\x00\x00\x18ftypmp42\x00\x00\x00\x00";
const MOV: &[u8] = b"\x00\x00\x00\x14ftypqt  \x00\x00\x00\x00";
const MP3: &[u8] = b"ID3\x03\x00\x00\x00\x00\x00\x00";
const PDF: &[u8] = b"%PDF-1.7\n";
const ELF: &[u8] = b"\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00";
const MZ: &[u8] = b"MZ\x90\x00\x03\x00\x00\x00";
const SHELL: &[u8] = b"#!/bin/sh\necho hi\n";
const HTML: &[u8] = b"<!DOCTYPE HTML><html></html>";
const ZIP: &[u8] = b"PK\x03\x04\x14\x00\x00\x00\x08\x00";
const TIFF: &[u8] = b"II\x2A\x00\x08\x00\x00\x00";

#[test]
fn images_by_extension_and_magic() {
    for (name, bytes) in [
        ("photo.jpg", JPEG),
        ("photo.png", PNG),
        ("photo.gif", GIF),
        ("photo.webp", WEBP),
        ("photo.heic", HEIC),
    ] {
        assert_eq!(classify(name, bytes), FileKind::Image, "{name}");
    }
}

#[test]
fn an_image_needs_extension_and_bytes() {
    for (name, bytes) in [
        ("photo.bin", PNG),
        ("PHOTO.JPG", &[][..]),
        ("photo.png", &[][..]),
        ("notes.txt", PNG),
        (
            "a.jpg",
            &b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>"[..],
        ),
        ("a.png", TIFF),
        ("a.png", JPEG),
    ] {
        assert_eq!(classify(name, bytes), FileKind::Other, "{name}");
    }
}

#[test]
fn an_executable_named_jpg_is_not_an_image() {
    for bytes in [ELF, MZ, SHELL] {
        assert_eq!(classify("photo.jpg", bytes), FileKind::Dangerous);
    }
}

#[test]
fn video_audio_and_pdf() {
    assert_eq!(classify("clip.mp4", MP4), FileKind::Video);
    assert_eq!(classify("clip.mov", MOV), FileKind::Video);
    assert_eq!(classify("clip.bin", MP4), FileKind::Video);
    assert_eq!(classify("song.mp3", MP3), FileKind::Audio);
    assert_eq!(classify("song.bin", MP3), FileKind::Audio);
    assert_eq!(classify("doc.pdf", PDF), FileKind::Pdf);
    assert_eq!(classify("doc.bin", PDF), FileKind::Pdf);
}

#[test]
fn calendar_and_contact_by_extension() {
    assert_eq!(classify("cita.ics", b"BEGIN:VCALENDAR"), FileKind::Calendar);
    assert_eq!(classify("ana.vcf", b"BEGIN:VCARD"), FileKind::Contact);
}

#[test]
fn every_dangerous_extension_is_dangerous() {
    let dangerous = [
        "exe", "msi", "bat", "ps1", "sh", "AppImage", "apk", "dmg", "pkg", "deb", "jar", "lnk",
        "desktop", "url", "webloc", "scr", "js", "vbs", "docm", "xlsm", "pptm", "html", "xhtml",
        "svg", "zip", "rar", "7z", "tar", "gz", "bz2", "xz", "zst",
    ];
    for ext in dangerous {
        assert_eq!(
            classify(&format!("file.{ext}"), b"plain text"),
            FileKind::Dangerous,
            "{ext}"
        );
    }
}

#[test]
fn executable_magic_bytes_are_dangerous() {
    for (name, bytes) in [
        ("photo.jpg", ELF),
        ("photo.jpg", MZ),
        ("notes.txt", SHELL),
        ("notes.txt", HTML),
        ("photo.png", ZIP),
    ] {
        assert_eq!(classify(name, bytes), FileKind::Dangerous, "{name}");
    }
}

#[test]
fn when_name_and_magic_differ_the_more_dangerous_wins() {
    assert_eq!(classify("photo.svg", PNG), FileKind::Dangerous);
    assert_eq!(classify("photo.jpg", PDF), FileKind::Pdf);
    assert_eq!(classify("photo.pdf", PNG), FileKind::Pdf);
}

#[test]
fn other_and_unknown_are_other() {
    assert_eq!(classify("notes.txt", b"hello"), FileKind::Other);
    assert_eq!(classify("odd", b"\x01\x02\x03"), FileKind::Other);
    assert_eq!(classify("odd", &[]), FileKind::Other);
}

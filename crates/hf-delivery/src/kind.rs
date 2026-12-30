//! File kinds, from the name's extension and the first bytes, the more dangerous of the two winning.

use std::path::Path;

use infer::MatcherType;

/// What a file is, from the point of view of acting on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    /// JPEG, PNG, HEIC, WebP, GIF.
    Image,
    /// MP4, MOV and other video formats.
    Video,
    /// Audio.
    Audio,
    /// PDF.
    Pdf,
    /// `.ics`.
    Calendar,
    /// `.vcf`.
    Contact,
    /// Executables, installers, scripts, shortcuts, Office with macros, HTML, XHTML, SVG and archives.
    Dangerous,
    /// Anything else: only shown.
    Other,
}

/// Extensions that are never opened, not even with a button (a closed list).
const DANGEROUS_EXT: &[&str] = &[
    // Executables, installers, scripts and shortcuts.
    "exe", "msi", "bat", "ps1", "sh", "appimage", "apk", "dmg", "pkg", "deb", "jar", "lnk",
    "desktop", "url", "webloc", "scr", "js", "vbs", // Office with macros.
    "docm", "dotm", "xlsm", "xltm", "pptm", "potm", "ppam", "xlam",
    // HTML, XHTML and SVG.
    "html", "htm", "xhtml", "xht", "svg", "svgz", // Archives.
    "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "zstd",
    "lz4", "cab", "ar", "cpio", "rpm", "crx", "swf", "ps", "lz", "lzma",
];

const VIDEO_EXT: &[&str] = &["mp4", "mov", "m4v", "webm", "mkv", "avi"];
const AUDIO_EXT: &[&str] = &["mp3", "wav", "flac", "ogg", "m4a", "aac", "opus"];

/// Classifies a file by its name and its first bytes; when they differ, the more dangerous wins.
/// An image needs both the extension and the bytes to say the same image format, one of the closed
/// list of `image_format_of_ext`.
#[must_use]
pub fn classify(name: &str, first_bytes: &[u8]) -> FileKind {
    let ext = extension_of(name);
    let by_extension = ext.as_deref().map_or(FileKind::Other, from_extension);
    let by_magic = magic_kind(first_bytes);
    if by_extension == FileKind::Image || by_magic == FileKind::Image {
        return image_or_other(ext.as_deref(), by_extension, by_magic, first_bytes);
    }
    if rank(by_magic) > rank(by_extension) {
        by_magic
    } else {
        by_extension
    }
}

fn image_or_other(
    ext: Option<&str>,
    by_extension: FileKind,
    by_magic: FileKind,
    first_bytes: &[u8],
) -> FileKind {
    let same_format = ext
        .and_then(image_format_of_ext)
        .is_some_and(|format| image_format_of_bytes(first_bytes) == Some(format));
    if by_extension == FileKind::Image && by_magic == FileKind::Image && same_format {
        return FileKind::Image;
    }
    let other = if by_extension == FileKind::Image {
        by_magic
    } else {
        by_extension
    };
    if rank(other) > rank(FileKind::Image) {
        other
    } else {
        FileKind::Other
    }
}

fn extension_of(name: &str) -> Option<String> {
    Path::new(name)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
}

fn from_extension(ext: &str) -> FileKind {
    if DANGEROUS_EXT.contains(&ext) {
        FileKind::Dangerous
    } else if image_format_of_ext(ext).is_some() {
        FileKind::Image
    } else if VIDEO_EXT.contains(&ext) {
        FileKind::Video
    } else if AUDIO_EXT.contains(&ext) {
        FileKind::Audio
    } else if ext == "pdf" {
        FileKind::Pdf
    } else if ext == "ics" {
        FileKind::Calendar
    } else if ext == "vcf" {
        FileKind::Contact
    } else {
        FileKind::Other
    }
}

fn image_format_of_ext(ext: &str) -> Option<&'static str> {
    match ext {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        "heic" => Some("image/heif"),
        _ => None,
    }
}

/// The image format of the bytes, if it is one of those known here.
fn image_format_of_bytes(first_bytes: &[u8]) -> Option<&'static str> {
    let kind = infer::get(first_bytes)?;
    match kind.mime_type() {
        "image/jpeg" | "image/png" | "image/gif" | "image/webp" | "image/heif" => {
            Some(kind.mime_type())
        }
        _ => None,
    }
}

fn magic_kind(first_bytes: &[u8]) -> FileKind {
    let Some(kind) = infer::get(first_bytes) else {
        return FileKind::Other;
    };
    match kind.matcher_type() {
        MatcherType::App => FileKind::Dangerous,
        MatcherType::Image => FileKind::Image,
        MatcherType::Video => FileKind::Video,
        MatcherType::Audio => FileKind::Audio,
        _ => {
            if kind.mime_type() == "application/pdf" {
                FileKind::Pdf
            } else if matches!(kind.mime_type(), "text/html" | "text/x-shellscript")
                || DANGEROUS_EXT.contains(&kind.extension())
            {
                FileKind::Dangerous
            } else {
                FileKind::Other
            }
        }
    }
}

fn rank(kind: FileKind) -> u8 {
    match kind {
        FileKind::Dangerous => 4,
        FileKind::Video
        | FileKind::Audio
        | FileKind::Pdf
        | FileKind::Calendar
        | FileKind::Contact => 3,
        FileKind::Image => 2,
        FileKind::Other => 1,
    }
}

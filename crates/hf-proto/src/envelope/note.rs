//! Kind-3 notes (wire.md §4.8): a short text or a link, at manifest key 15.
//!
//! The wire layer checks UTF-8 and the lengths of §13 and nothing else: it does not parse a URL or strip
//! characters, and the note carries no action a sender could order.

use crate::Error;
use crate::cbor::{Reader, write_text};
use crate::common::{Ext, MapWriter, Message, codec, read_map};
use crate::limits::{MANIFEST_PLAINTEXT_MAX, NOTE_TEXT_MAX, NOTE_TITLE_MAX, NOTE_URL_MAX};

/// Note type 1: text.
pub const NOTE_TEXT: u64 = 1;
/// Note type 2: link.
pub const NOTE_LINK: u64 = 2;

/// `note = {1: type, 2: text, 3: url, 4: title}` of a kind-3 manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    /// Type 1: a text and an optional title.
    Text {
        /// Key 2, 1 to 65536 bytes.
        text: String,
        /// Key 4, 1 to 256 bytes.
        title: Option<String>,
        /// Unknown keys.
        ext: Ext,
    },
    /// Type 2: a URL and an optional title.
    Link {
        /// Key 3, 1 to 4096 bytes, not interpreted here.
        url: String,
        /// Key 4, 1 to 256 bytes.
        title: Option<String>,
        /// Unknown keys.
        ext: Ext,
    },
    /// A type this version does not know: the receiver drops the note and answers `unsupported` naming
    /// `ty` (§4.8, §7.3), and acts on nothing. The map is kept as received.
    Unknown {
        /// Key 1.
        ty: u64,
        /// The encoded map.
        map: Vec<u8>,
    },
}

impl Message for Note {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let start = r.position();
        let (mut ty, mut text, mut url, mut title) = (None, None, None, None);
        let mut ext = Ext::default();
        // Key 1 comes first (keys strictly increase), so an unknown type is recognized before keys 2 to 4
        // are read: their shape is whatever that later version defines (§4.8).
        read_map(r, None, &mut ext, |key, r| {
            match key {
                1 => ty = Some(r.uint()?),
                _ if matches!(ty, Some(NOTE_TEXT | NOTE_LINK)) => match key {
                    2 => text = Some(r.text(1, NOTE_TEXT_MAX)?.to_owned()),
                    3 => url = Some(r.text(1, NOTE_URL_MAX)?.to_owned()),
                    4 => title = Some(r.text(1, NOTE_TITLE_MAX)?.to_owned()),
                    _ => return Ok(false),
                },
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        let ty = ty.ok_or(Error::BadRequest)?;
        match (ty, text, url) {
            (NOTE_TEXT, Some(text), None) => Ok(Note::Text { text, title, ext }),
            (NOTE_LINK, None, Some(url)) => Ok(Note::Link { url, title, ext }),
            // A type 1 note MUST NOT carry key 3 and a type 2 note MUST NOT carry key 2 (§4.8).
            (NOTE_TEXT | NOTE_LINK, _, _) => Err(Error::BadRequest),
            (ty, _, _) => Ok(Note::Unknown {
                ty,
                map: r.input()[start..r.position()].to_vec(),
            }),
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Note::Text { text, title, ext } => {
                let mut w = MapWriter::default();
                w.uint(1, NOTE_TEXT).field(2, |o| write_text(o, text));
                write_title(&mut w, title.as_deref());
                w.finish(ext, out);
            }
            Note::Link { url, title, ext } => {
                let mut w = MapWriter::default();
                w.uint(1, NOTE_LINK).field(3, |o| write_text(o, url));
                write_title(&mut w, title.as_deref());
                w.finish(ext, out);
            }
            Note::Unknown { map, .. } => out.extend_from_slice(map),
        }
    }
}

fn write_title(w: &mut MapWriter, title: Option<&str>) {
    if let Some(t) = title {
        w.field(4, |o| write_text(o, t));
    }
}

codec!(Note, MANIFEST_PLAINTEXT_MAX);

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::Note;

    #[test]
    fn unknown_type_ignores_the_shape_of_the_other_keys() {
        // {1: 3, 2: h'00'}: a later type 3 may use key 2 as bytes; a type-1 key 2 would be text.
        let bytes = [0xa2, 0x01, 0x03, 0x02, 0x41, 0x00];
        let note = Note::decode(&bytes).unwrap();
        assert_eq!(
            note,
            Note::Unknown {
                ty: 3,
                map: bytes.to_vec()
            }
        );
        assert_eq!(note.encode(), bytes);
    }
}

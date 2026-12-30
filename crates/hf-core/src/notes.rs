//! The one place that checks a note, both ways: what arrives comes from another device.

use hf_note::{Scheme, check_link, clean_text};
use hf_proto::common::Ext;
use hf_proto::envelope::note::Note;
use hf_proto::limits::NOTE_TEXT_MAX;
use serde::{Deserialize, Serialize};

use crate::api::NoteInput;
use crate::error::Error;

/// What the history keeps of a note.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NoteRecord {
    /// The checked URL of a link, http or https.
    pub(crate) link: Option<String>,
    /// The host of the link, as it is shown.
    pub(crate) host: Option<String>,
    /// The cleaned text.
    pub(crate) text: Option<String>,
}

impl NoteRecord {
    /// The bytes of what it keeps.
    pub(crate) fn bytes(&self) -> u64 {
        let kept = self.link.as_ref().or(self.text.as_ref());
        kept.map_or(0, |s| s.len() as u64)
    }

    /// What was asked to be sent, to send it again.
    pub(crate) fn input(&self) -> NoteInput {
        match &self.link {
            Some(url) => NoteInput::Link(url.clone()),
            None => NoteInput::Text(self.text.clone().unwrap_or_default()),
        }
    }
}

/// The note to seal for what this device sends, and what its history keeps of it.
///
/// # Errors
/// `Usage` for a link that is not http or https, and for a text that is empty or too long once
/// cleaned. Neither error quotes the note.
pub(crate) fn outgoing(input: NoteInput) -> Result<(Note, NoteRecord), Error> {
    match input {
        NoteInput::Link(url) => {
            let link = check_link(&url);
            if !matches!(link.scheme, Scheme::Http | Scheme::Https) || link.url.is_empty() {
                return Err(Error::Usage("only an http or https link is sent".into()));
            }
            let kept = NoteRecord {
                link: Some(link.url.clone()),
                host: Some(link.display_host),
                text: None,
            };
            let note = Note::Link {
                url: link.url,
                title: None,
                ext: Ext::default(),
            };
            Ok((note, kept))
        }
        NoteInput::Text(text) => {
            let text = clean_text(&text);
            if text.is_empty() || text.len() as u64 > NOTE_TEXT_MAX {
                let error = format!("a text takes 1 to {NOTE_TEXT_MAX} bytes");
                return Err(Error::Usage(error));
            }
            let kept = NoteRecord {
                text: Some(text.clone()),
                ..NoteRecord::default()
            };
            let note = Note::Text {
                text,
                title: None,
                ext: Ext::default(),
            };
            Ok((note, kept))
        }
    }
}

/// What is kept of a note that arrived. A link that is not http or https is only text.
pub(crate) fn received(note: Note) -> NoteRecord {
    let raw = match note {
        Note::Text { text, .. } => text,
        Note::Link { url, .. } => {
            let link = check_link(&url);
            if matches!(link.scheme, Scheme::Http | Scheme::Https) && !link.url.is_empty() {
                return NoteRecord {
                    link: Some(link.url),
                    host: Some(link.display_host),
                    text: None,
                };
            }
            url
        }
        Note::Unknown { .. } => return NoteRecord::default(),
    };
    NoteRecord {
        text: Some(clean_text(&raw)),
        ..NoteRecord::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(url: &str) -> NoteRecord {
        received(Note::Link {
            url: url.into(),
            title: None,
            ext: Ext::default(),
        })
    }

    #[test]
    fn a_text_is_cleaned() {
        let got = received(Note::Text {
            text: "hel\u{200B}lo".into(),
            title: None,
            ext: Ext::default(),
        });
        assert_eq!(got.text.as_deref(), Some("hello"));
        assert_eq!((got.link, got.host), (None, None));
    }

    #[test]
    fn a_javascript_link_is_kept_as_text_only() {
        let got = link("javascript:alert\u{202E}(1)");
        assert_eq!(got.text.as_deref(), Some("javascript:alert(1)"));
        assert_eq!((got.link, got.host), (None, None));
    }

    #[test]
    fn a_link_keeps_its_host() {
        let got = link("https://example.org/a?b=1");
        assert_eq!(got.link.as_deref(), Some("https://example.org/a?b=1"));
        assert_eq!(got.host.as_deref(), Some("example.org"));
        assert_eq!(got.text, None);
    }
}

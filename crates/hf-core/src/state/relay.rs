//! The relays this device uses.

use serde::{Deserialize, Serialize};

/// The relay a device uses.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Relay {
    /// Base URL, as given to `relay set`.
    pub url: String,
    /// Allows `http://` (and so `ws://`): tests and local development only.
    pub dev: bool,
    /// A DER certificate to trust instead of the web roots, hex-encoded.
    pub pin_cert: Option<String>,
}

/// This user's own `iroh-relay`, from `relay set --iroh-relay`, with the certificate pinned for it.
#[derive(Debug, Clone, Serialize)]
pub struct IrohRelay {
    /// Relay URL, as given to `relay set`.
    pub url: String,
    /// A DER certificate to trust for this relay instead of the web roots, hex-encoded.
    pub pin_cert: Option<String>,
    /// The relay announced it (wire §8.13): it follows what the relay says. `false` for one the user gave.
    pub announced: bool,
}

impl<'de> Deserialize<'de> for IrohRelay {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Saved {
            Old(String),
            New {
                url: String,
                #[serde(default)]
                pin_cert: Option<String>,
                #[serde(default)]
                announced: bool,
            },
        }
        Ok(match Saved::deserialize(deserializer)? {
            Saved::Old(url) => IrohRelay {
                url,
                pin_cert: None,
                announced: false,
            },
            Saved::New {
                url,
                pin_cert,
                announced,
            } => IrohRelay {
                url,
                pin_cert,
                announced,
            },
        })
    }
}

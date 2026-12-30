//! The steps of a pairing.

use hf_core::api as core;

use super::number;

/// What a pairing tells the shell.
#[derive(uniffi::Enum)]
pub enum PairingStep {
    /// The link to show as a QR code.
    ShowLink {
        /// The link.
        link: String,
    },
    /// The code to show.
    ShowCode {
        /// The code.
        code: String,
    },
    /// Ask the user to compare.
    Emojis {
        /// The same four on both devices.
        emojis: Vec<String>,
        /// The other device's name.
        peer_name: String,
        /// Its platform.
        platform: i64,
        /// It is another person's device.
        person: bool,
    },
    /// The pair is stored.
    Paired {
        /// The other device's name.
        name: String,
    },
    /// The pairing ended with nothing stored.
    Failed {
        /// Why.
        reason: PairFailure,
    },
}

impl From<core::PairingStep> for PairingStep {
    fn from(step: core::PairingStep) -> Self {
        use core::PairingStep as S;
        match step {
            S::ShowLink(link) => PairingStep::ShowLink { link },
            S::ShowCode(code) => PairingStep::ShowCode { code },
            S::Emojis {
                emojis,
                peer_name,
                platform,
                person,
            } => PairingStep::Emojis {
                emojis: emojis.into(),
                peer_name,
                platform: number(platform),
                person,
            },
            S::Paired { name } => PairingStep::Paired { name },
            S::Failed(reason) => PairingStep::Failed {
                reason: reason.into(),
            },
        }
    }
}

/// Why a pairing failed.
#[derive(Debug, uniffi::Enum)]
pub enum PairFailure {
    /// The invite was already used.
    Used,
    /// The invite expired.
    Expired,
    /// One of the two users said no.
    Refused,
    /// The other device did not answer in time.
    Timeout,
    /// An own-device link that was not scanned.
    NotFromCamera,
    /// Anything else.
    Other,
}

impl From<core::PairFailure> for PairFailure {
    fn from(failure: core::PairFailure) -> Self {
        use core::PairFailure as F;
        match failure {
            F::Used => PairFailure::Used,
            F::Expired => PairFailure::Expired,
            F::Refused => PairFailure::Refused,
            F::Timeout => PairFailure::Timeout,
            F::NotFromCamera => PairFailure::NotFromCamera,
            // The phones have no words of their own for it yet.
            F::Already | F::Other => PairFailure::Other,
        }
    }
}

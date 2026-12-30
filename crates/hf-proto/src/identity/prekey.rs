//! The prekey (wire.md §3.2).

use crate::Error;
use crate::cbor::{Reader, write_text};
use crate::common::{
    Ext, MapWriter, Message, PublicKey, Signable, Signed, codec, read_map, require,
};
use crate::limits::{AGE_RECIPIENT_MAX, CARD_MAX};

/// `prekey`, signed as `signed<prekey>` with domain `homeflight/v1/prekey`. The recipient string is not
/// parsed here: `hf-crypto` checks that it is an `age::pq` recipient (§3.2 rule 3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Prekey {
    /// Key 1: identity key of the owner.
    pub identity: PublicKey,
    /// Key 2: creation time; also identifies the prekey in envelope headers.
    pub created: u64,
    /// Key 3: `age::pq` recipient string, 1 to 4096 bytes.
    pub recipient: String,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

const PREKEY_KEYS: [u64; 3] = [1, 2, 3];

impl Message for Prekey {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut p = Prekey::default();
        let mut seen = 0u64;
        read_map(r, Some(&PREKEY_KEYS), &mut p.ext, |key, r| {
            match key {
                1 => p.identity = r.fixed()?,
                2 => p.created = r.time()?,
                3 => r.text(1, AGE_RECIPIENT_MAX)?.clone_into(&mut p.recipient),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1110)?;
        Ok(p)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.identity)
            .uint(2, self.created)
            .field(3, |o| write_text(o, &self.recipient))
            .finish(&self.ext, out);
    }
}

impl Signable for Prekey {
    const DOMAIN: &'static str = "homeflight/v1/prekey";
    const MAX_SIGNED: u64 = CARD_MAX;
}

codec!(Prekey, CARD_MAX);

/// `signed-prekey = signed<prekey>`.
pub type SignedPrekey = Signed<Prekey>;

//! The device card (wire.md §3.3).

mod parts;

pub use parts::{Guardian, IrohNode, RelayEntry};

use super::write_items;
use crate::Error;
use crate::cbor::{Reader, write_array_head, write_text, write_uint};
use crate::common::{
    Ext, MapWriter, Message, PublicKey, Signable, Signed, codec, read_map, require,
};
use crate::identity::prekey::{Prekey, SignedPrekey};
use crate::limits::{CARD_MAX, DEVICE_NAME_MAX, MAX_ARRAY_ELEMENTS, RELAYS_PER_CARD};

/// The feature of an Android tablet (§3.3): its platform stays 6, so that who does not know this treats it as
/// the Android device it is.
pub const TABLET: u64 = 20;

/// What the apps call an Android tablet, beside the platforms of key 4; never in a card.
pub const ANDROID_TABLET: u64 = 7;

impl Card {
    /// What the apps show the device as: key 4, or [`ANDROID_TABLET`].
    #[must_use]
    pub fn shown_platform(&self) -> u64 {
        if self.platform == 6 && self.features.contains(&TABLET) {
            ANDROID_TABLET
        } else {
            self.platform
        }
    }
}

/// `card`, signed as `signed<card>` with domain `homeflight/v1/card`. Decoding keeps an unknown platform
/// or wake as received (§2.2 rule 4, §3.3) and rejects a prekey whose identity is not key 1 (§3.3 key 8);
/// unknown feature numbers are kept. The prekey's signature and freshness are checked by `hf-crypto`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Card {
    /// Key 1: identity key; MUST equal the signer.
    pub identity: PublicKey,
    /// Key 2: increases with every new card of this identity.
    pub seq: u64,
    /// Key 3: device name, 1 to 64 bytes of UTF-8.
    pub name: String,
    /// Key 4: 1 Linux, 2 Windows, 3 macOS, 4 iOS, 5 iPadOS, 6 Android; any other value is kept.
    pub platform: u64,
    /// Key 5: feature numbers, as received.
    pub features: Vec<u64>,
    /// Key 6: 0 none, 1 APNs, 2 FCM; any other value is kept and means no wake.
    pub wake: u64,
    /// Key 7: largest transfer downloaded while asleep, in bytes; 0 if none.
    pub nse_budget: u64,
    /// Key 8: current prekey, same identity.
    pub prekey: SignedPrekey,
    /// Key 9: iroh node.
    pub iroh: IrohNode,
    /// Key 10: 1 to 4 relays.
    pub relays: Vec<RelayEntry>,
    /// Key 11: guardian capacity.
    pub guardian: Option<Guardian>,
    // Key 12 is reserved (wire.md §3.3): a card that carries it keeps it as an unknown key.
    /// Key 13: when the card was signed.
    pub issued: u64,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

const CARD_KEYS: [u64; 12] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 13];

impl Card {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            1 => self.identity = r.fixed()?,
            2 => self.seq = r.uint()?,
            3 => r.text(1, DEVICE_NAME_MAX)?.clone_into(&mut self.name),
            4 => self.platform = r.uint()?,
            5 => self.features = r.array(0, MAX_ARRAY_ELEMENTS, 1, Reader::uint)?,
            6 => self.wake = r.uint()?,
            7 => self.nse_budget = r.uint()?,
            8 => self.prekey = Signed::<Prekey>::read(r)?,
            9 => self.iroh = IrohNode::read(r)?,
            10 => self.relays = r.array(1, RELAYS_PER_CARD, 1, RelayEntry::read)?,
            11 => self.guardian = Some(Guardian::read(r)?),
            13 => self.issued = r.time()?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Message for Card {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut c = Card::default();
        let mut seen = 0u64;
        let mut ext = Ext::default();
        read_map(r, Some(&CARD_KEYS), &mut ext, |key, r| {
            let known = c.read_field(key, r)?;
            if known {
                seen |= 1 << key;
            }
            Ok(known)
        })?;
        c.ext = ext;
        require(seen, 0b10_0111_1111_1110)?;
        if c.prekey.unverified().identity != c.identity {
            return Err(Error::BadRequest);
        }
        Ok(c)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.bytes(1, &self.identity)
            .uint(2, self.seq)
            .field(3, |o| write_text(o, &self.name))
            .uint(4, self.platform)
            .field(5, |o| {
                write_array_head(o, self.features.len());
                self.features.iter().for_each(|f| write_uint(o, *f));
            })
            .uint(6, self.wake)
            .uint(7, self.nse_budget)
            .field(8, |o| self.prekey.write(o))
            .field(9, |o| self.iroh.write(o))
            .field(10, |o| write_items(o, &self.relays));
        if let Some(g) = &self.guardian {
            w.field(11, |o| g.write(o));
        }
        w.uint(13, self.issued).finish(&self.ext, out);
    }
}

impl Signable for Card {
    const DOMAIN: &'static str = "homeflight/v1/card";
    const MAX_SIGNED: u64 = CARD_MAX;
}

codec!(Card, CARD_MAX);

/// `signed-card = signed<card>`.
pub type SignedCard = Signed<Card>;

/// Reads a `signed-card` embedded in another message, at most [`CARD_MAX`] bytes (§13), checked before
/// it is decoded (by [`Signed`]).
///
/// # Errors
/// As [`Message::read`], and `BadRequest` for a longer card.
pub fn read_signed_card(r: &mut Reader<'_>) -> Result<SignedCard, Error> {
    SignedCard::read(r)
}

//! Holders (wire.md §5): the hold head that wraps object 0 for a guardian, and the signed hold
//! instructions sealed inside it.
//!
//! Byte layouts and the checks a holder can make on them alone (§5.2 rule 2 and the table of §5.1). Which
//! senders a guardian accepts, its space and time limits, and when it deletes a transfer are decided by
//! the holder. The instructions are an age object here; `hf-crypto` opens it and checks the signature.

use crate::Error;
use crate::cbor::Reader;
use crate::common::{
    Ext, Id16, MapWriter, Message, PublicKey, SendToken, Signable, Signed, Verified, codec,
    read_map, require,
};
use crate::control::read_wake_token;
use crate::envelope::header::{EnvelopeHeader, Head};
use crate::identity::card::{SignedCard, read_signed_card};
use crate::limits::{CHUNK_OBJECT_MAX, CHUNKS_PER_TRANSFER, HEAD_MAX, HOLD_MAX};

/// `hold-head = {1: sealed instructions, 2: head}`: object 0 of a transfer handed to a guardian (§5.1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoldHead {
    /// Key 1: the age object holding the encoded `signed-hold`, sealed to the guardian's prekey.
    pub instructions: Vec<u8>,
    /// Key 2: the plain head the holder delivers (§5.2 rule 3).
    pub head: Head,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

/// Object 0 as a holder receives it: a plain head (an envelope addressed to the holder itself, such as
/// an `ack`) or a hold head. The two are told apart by the type of key 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObjectZero {
    /// `head` (§4.1).
    Head(Head),
    /// `hold-head` (§5.1).
    Hold(HoldHead),
}

impl Message for ObjectZero {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut ext = Ext::default();
        let (mut header, mut manifest, mut sealed, mut head) = (None, None, None, None);
        read_map(r, Some(&[1, 2]), &mut ext, |key, r| {
            match key {
                1 if r.at_map() => header = Some(EnvelopeHeader::read(r)?),
                1 => sealed = Some(r.bytes(1, HEAD_MAX)?.to_vec()),
                2 if r.at_map() => head = Some(Head::read(r)?),
                2 => manifest = Some(r.bytes(1, HEAD_MAX)?.to_vec()),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        match (header, manifest, sealed, head) {
            (Some(header), Some(manifest), None, None) => Ok(ObjectZero::Head(Head {
                header,
                manifest,
                ext,
            })),
            (None, None, Some(instructions), Some(head)) => Ok(ObjectZero::Hold(HoldHead {
                instructions,
                head,
                ext,
            })),
            _ => Err(Error::BadRequest),
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            ObjectZero::Head(h) => h.write(out),
            ObjectZero::Hold(h) => h.write(out),
        }
    }
}

codec!(ObjectZero, HEAD_MAX);

impl Message for HoldHead {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        match ObjectZero::read(r)? {
            ObjectZero::Hold(h) => Ok(h),
            ObjectZero::Head(_) => Err(Error::BadRequest),
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.instructions)
            .field(2, |o| self.head.write(o))
            .finish(&self.ext, out);
    }
}

codec!(HoldHead, HEAD_MAX);

/// `hold-instructions`, signed as `signed<hold-instructions>` with domain `homeflight/v1/hold` by the
/// sender's identity (§5.1). Decoding fails when `objects` is not in `1..=16385` (1 + chunks, §4.3).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HoldInstructions {
    /// Key 1: MUST equal the head's transfer id.
    pub transfer_id: Id16,
    /// Key 2: the signer.
    pub sender: PublicKey,
    /// Key 3: card of the device to deliver to.
    pub target: SignedCard,
    /// Key 4: token for the target's relays and direct server.
    pub send_token: SendToken,
    /// Key 5: an encoded wake token for the target, as received.
    pub wake_token: Option<Vec<u8>>,
    /// Key 6: hold until; not later than the manifest's `expires`.
    pub hold_until: u64,
    /// Key 7: 1 + number of chunks.
    pub objects: u64,
    /// Key 8: sum of all object lengths.
    pub total_bytes: u64,
    /// Key 9: device id of the guardian the instructions are for.
    pub holder: Id16,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

const HOLD_KEYS: [u64; 9] = [1, 2, 3, 4, 5, 6, 7, 8, 9];

impl HoldInstructions {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            1 => self.transfer_id = r.fixed()?,
            2 => self.sender = r.fixed()?,
            3 => self.target = read_signed_card(r)?,
            4 => self.send_token = r.fixed()?,
            5 => self.wake_token = Some(read_wake_token(r)?),
            6 => self.hold_until = r.time()?,
            7 => self.objects = r.uint()?,
            8 => self.total_bytes = r.uint()?,
            9 => self.holder = r.fixed()?,
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// The checks of §5.1 and §5.2 rule 2 that need only the verified instructions, the hold head, the
    /// holder's own device id and the time: key 1 is the head's transfer id, key 7 is 1 + its chunk
    /// count, key 8 is at most a head and `objects - 1` chunk objects, key 9 is `holder`, and
    /// `hold_until` is not in the past.
    ///
    /// # Errors
    /// `Rejected` when any of them fails (the reason is not told, §4.6).
    pub fn check(
        instructions: &Verified<Self>,
        head: &Head,
        holder: &Id16,
        now: u64,
    ) -> Result<(), Error> {
        let h = &**instructions;
        let most_bytes = (h.objects.saturating_sub(1))
            .checked_mul(CHUNK_OBJECT_MAX)
            .and_then(|c| c.checked_add(HEAD_MAX));
        let ok = h.transfer_id == head.header.transfer_id
            && head.header.chunk_count.checked_add(1) == Some(h.objects)
            && most_bytes.is_some_and(|m| h.total_bytes <= m)
            && h.holder == *holder
            && h.hold_until >= now;
        if ok { Ok(()) } else { Err(Error::Rejected) }
    }
}

impl Message for HoldInstructions {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut h = HoldInstructions::default();
        let (mut seen, mut ext) = (0u64, Ext::default());
        read_map(r, Some(&HOLD_KEYS), &mut ext, |key, r| {
            let known = h.read_field(key, r)?;
            if known {
                seen |= 1 << key;
            }
            Ok(known)
        })?;
        h.ext = ext;
        require(seen, 0b11_1101_1110)?;
        if !(1..=CHUNKS_PER_TRANSFER + 1).contains(&h.objects) {
            return Err(Error::BadRequest);
        }
        Ok(h)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.bytes(1, &self.transfer_id)
            .bytes(2, &self.sender)
            .field(3, |o| self.target.write(o))
            .bytes(4, &self.send_token);
        if let Some(t) = &self.wake_token {
            w.field(5, |o| o.extend_from_slice(t));
        }
        w.uint(6, self.hold_until)
            .uint(7, self.objects)
            .uint(8, self.total_bytes)
            .bytes(9, &self.holder)
            .finish(&self.ext, out);
    }
}

impl Signable for HoldInstructions {
    const DOMAIN: &'static str = "homeflight/v1/hold";
    const MAX_SIGNED: u64 = HOLD_MAX;
}

codec!(HoldInstructions, HOLD_MAX);

/// `signed-hold = signed<hold-instructions>`, the plaintext of hold head key 1.
pub type SignedHold = Signed<HoldInstructions>;

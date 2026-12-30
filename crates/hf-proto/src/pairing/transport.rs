//! The `pair-transport` items exchanged after the handshake (wire.md §9.5): `pair-payload` and `pair-done`,
//! told apart by key 1.

use super::{enumerated, read_bool, write_bool};
use crate::Error;
use crate::cbor::{Reader, decode_all, write_array_head, write_text};
use crate::common::{
    Ext, Id16, MapWriter, Message, SendToken, Signature, Signed, codec, read_map, require,
};
use crate::identity::card::{SignedCard, read_signed_card};
use crate::limits::{GRANT_LABEL_MAX, PAIR_TRANSPORT_ITEM_MAX as MAX, WAKE_TOKENS_PER_PAIRING};
use crate::push::{WakeToken, read_wake_token};

/// Reads a map whose key 1 must be `ty`, as [`read_map`] with `crit` known keys `crit`; fails unless every
/// key of `required` (bit `k` for key `k`; key 1 is added) is present.
fn read_item<'b>(
    r: &mut Reader<'b>,
    ty: u64,
    crit: Option<&[u64]>,
    required: u64,
    ext: &mut Ext,
    mut field: impl FnMut(u64, &mut Reader<'b>) -> Result<bool, Error>,
) -> Result<(), Error> {
    let mut seen = 0u64;
    read_map(r, crit, ext, |key, r| {
        let known = if key == 1 {
            if r.uint()? != ty {
                return Err(Error::BadRequest);
            }
            true
        } else {
            field(key, r)?
        };
        if known {
            seen |= 1 << key;
        }
        Ok(known)
    })?;
    require(seen, required | 0b10)
}

/// `grant` (§9.5): the only folder the joiner of a folder invite may write to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Grant {
    /// Key 1: folder id.
    pub folder: Id16,
    /// Key 2: folder label, 1 to 64 bytes.
    pub label: String,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for Grant {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut g = Grant::default();
        let mut seen = 0u64;
        read_map(r, None, &mut g.ext, |key, r| {
            match key {
                1 => g.folder = r.fixed()?,
                2 => r.text(1, GRANT_LABEL_MAX)?.clone_into(&mut g.label),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b110)?;
        Ok(g)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.folder)
            .field(2, |o| write_text(o, &self.label))
            .finish(&self.ext, out);
    }
}

/// `pair-payload` (type 1): what each side sends first (§9.5 rule 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairPayload {
    /// Key 2: the sender's card.
    pub card: SignedCard,
    /// Key 3: identity signature over `h || role`, see [`super::binding_input`].
    pub binding: Signature,
    /// Key 4: 1 own device, 2 person.
    pub relation_type: u64,
    /// Key 5: relation id.
    pub relation: Id16,
    /// Key 6: the token the peer will use to send to me.
    pub send_token: SendToken,
    /// Key 7: the first wake tokens, 1 to 4.
    pub wake_tokens: Option<Vec<WakeToken>>,
    /// Key 8: inviter only, folder invites only.
    pub grant: Option<Grant>,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

impl Default for PairPayload {
    fn default() -> Self {
        PairPayload {
            card: Signed::default(),
            binding: [0; 64],
            relation_type: 0,
            relation: Id16::default(),
            send_token: SendToken::default(),
            wake_tokens: None,
            grant: None,
            ext: Ext::default(),
        }
    }
}

const PAYLOAD_KEYS: [u64; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

impl PairPayload {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            2 => self.card = read_signed_card(r)?,
            3 => self.binding = r.fixed()?,
            4 => self.relation_type = enumerated(r, 1..=2)?,
            5 => self.relation = r.fixed()?,
            6 => self.send_token = r.fixed()?,
            7 => {
                self.wake_tokens = Some(r.array(1, WAKE_TOKENS_PER_PAIRING, 1, read_wake_token)?);
            }
            8 => self.grant = Some(Grant::read(r)?),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn shape_ok(&self) -> bool {
        match self.relation_type {
            1 => self.grant.is_none(),
            _ => true,
        }
    }
}

impl Message for PairPayload {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut ext) = (PairPayload::default(), Ext::default());
        read_item(r, 1, Some(&PAYLOAD_KEYS), 0b111_1100, &mut ext, |key, r| {
            m.read_field(key, r)
        })?;
        m.ext = ext;
        if m.shape_ok() {
            Ok(m)
        } else {
            Err(Error::BadRequest)
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, 1)
            .field(2, |o| self.card.write(o))
            .bytes(3, &self.binding)
            .uint(4, self.relation_type)
            .bytes(5, &self.relation)
            .bytes(6, &self.send_token);
        if let Some(t) = &self.wake_tokens {
            w.field(7, |o| {
                write_array_head(o, t.len());
                for t in t {
                    t.write(o);
                }
            });
        }
        if let Some(g) = &self.grant {
            w.field(8, |o| g.write(o));
        }
        w.finish(&self.ext, out);
    }
}

codec!(PairPayload, MAX);

/// `pair-done` (type 2): the user's answer on this side (§9.5 rule 4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairDone {
    /// Key 2: accepted by the user.
    pub accepted: bool,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PairDone {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = PairDone::default();
        let mut ext = Ext::default();
        read_item(r, 2, None, 0b100, &mut ext, |key, r| {
            if key != 2 {
                return Ok(false);
            }
            m.accepted = read_bool(r)?;
            Ok(true)
        })?;
        m.ext = ext;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 2)
            .field(2, |o| write_bool(o, self.accepted))
            .finish(&self.ext, out);
    }
}

codec!(PairDone, MAX);

/// `pair-transport`: one item after the handshake, by its type at key 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairTransport {
    /// Type 1.
    Payload(Box<PairPayload>),
    /// Type 2.
    Done(PairDone),
}

impl PairTransport {
    /// Decodes one reassembled item of at most 1 MiB.
    ///
    /// # Errors
    /// `BadRequest` for a map without key 1 or of another type, or the error of the item's decoder.
    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        let ty = decode_all(bytes, MAX, |r| {
            let mut ty = None;
            read_map(r, None, &mut Ext::default(), |key, r| {
                if key != 1 {
                    return Ok(false);
                }
                ty = Some(r.uint()?);
                Ok(true)
            })?;
            ty.ok_or(Error::BadRequest)
        })?;
        Ok(match ty {
            1 => PairTransport::Payload(Box::new(PairPayload::decode(bytes)?)),
            2 => PairTransport::Done(PairDone::decode(bytes)?),
            _ => return Err(Error::BadRequest),
        })
    }

    /// The deterministic encoding.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        match self {
            PairTransport::Payload(m) => m.encode(),
            PairTransport::Done(m) => m.encode(),
        }
    }
}

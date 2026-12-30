//! What contacts and own devices learn of my devices (wire.md §3.5): the control maps `relation-sync`
//! (type 15) and `token-rotate` (21). Which counter or token number wins, and who may send which, is
//! decided by `hf-identity`.

use super::read_type;
use crate::Error;
use crate::cbor::Reader;
use crate::common::{Ext, Id16, MapWriter, Message, Signed, codec, read_map, require};
use crate::identity::card::{SignedCard, read_signed_card};
use crate::limits::MANIFEST_PLAINTEXT_MAX;
use crate::pairing::{read_bool, write_bool};

pub use crate::common::SendToken;
pub use crate::pairing::Grant;

/// Control type of `relation-sync`.
pub const TYPE_RELATION_SYNC: u64 = 15;
/// Control type of `token-rotate`.
pub const TYPE_TOKEN_ROTATE: u64 = 21;

/// `token-rotate`: the contact's new token toward the paired device.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenRotate {
    /// Key 2: relation id.
    pub relation: Id16,
    /// Key 3: new token the receiver uses toward the sender.
    pub token: SendToken,
    /// Key 4: its number.
    pub number: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for TokenRotate {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut t = TokenRotate::default();
        let mut seen = 0u64;
        read_map(r, None, &mut t.ext, |key, r| {
            match key {
                1 => read_type(r, TYPE_TOKEN_ROTATE)?,
                2 => t.relation = r.fixed()?,
                3 => t.token = r.fixed()?,
                4 => t.number = r.uint()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1_1110)?;
        Ok(t)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, TYPE_TOKEN_ROTATE)
            .bytes(2, &self.relation)
            .bytes(3, &self.token)
            .uint(4, self.number)
            .finish(&self.ext, out);
    }
}

codec!(TokenRotate, MANIFEST_PLAINTEXT_MAX);

/// `relation-sync`: a relation shared with own devices. `active = false` is a terminal tombstone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationSync {
    /// Key 2: relation id.
    pub relation: Id16,
    /// Key 3: 1 own device, 2 person.
    pub relation_type: u64,
    /// Key 4: the peer's card.
    pub card: SignedCard,
    /// Key 5: token I use to send to the peer.
    pub token_to_peer: SendToken,
    /// Key 6: token the peer uses to send to me.
    pub token_from_peer: SendToken,
    /// Key 7: folder grant.
    pub grant: Option<Grant>,
    /// Key 8: false for a tombstone.
    pub active: bool,
    /// Key 9: counter raised by the paired device.
    pub counter: u64,
    /// Key 10, only written when `true`: the user takes this person's sends without being asked.
    pub accepted: bool,
    /// Unknown keys.
    pub ext: Ext,
}

impl RelationSync {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            1 => read_type(r, TYPE_RELATION_SYNC)?,
            2 => self.relation = r.fixed()?,
            3 => {
                self.relation_type = r.uint()?;
                if !(1..=2).contains(&self.relation_type) {
                    return Err(Error::BadRequest);
                }
            }
            4 => self.card = read_signed_card(r)?,
            5 => self.token_to_peer = r.fixed()?,
            6 => self.token_from_peer = r.fixed()?,
            7 => self.grant = Some(Grant::read(r)?),
            8 => self.active = read_bool(r)?,
            9 => self.counter = r.uint()?,
            // `false` is said by leaving the key out.
            10 if read_bool(r)? => self.accepted = true,
            10 => return Err(Error::BadRequest),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Message for RelationSync {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut s = RelationSync {
            relation: Id16::default(),
            relation_type: 0,
            card: Signed::default(),
            token_to_peer: SendToken::default(),
            token_from_peer: SendToken::default(),
            grant: None,
            active: false,
            counter: 0,
            accepted: false,
            ext: Ext::default(),
        };
        let mut seen = 0u64;
        let mut ext = Ext::default();
        read_map(r, None, &mut ext, |key, r| {
            let known = s.read_field(key, r)?;
            if known {
                seen |= 1 << key;
            }
            Ok(known)
        })?;
        s.ext = ext;
        require(seen, 0b11_0111_1110)?;
        Ok(s)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, TYPE_RELATION_SYNC)
            .bytes(2, &self.relation)
            .uint(3, self.relation_type)
            .field(4, |o| self.card.write(o))
            .bytes(5, &self.token_to_peer)
            .bytes(6, &self.token_from_peer);
        if let Some(g) = &self.grant {
            w.field(7, |o| g.write(o));
        }
        w.field(8, |o| write_bool(o, self.active))
            .uint(9, self.counter);
        if self.accepted {
            w.field(10, |o| write_bool(o, true));
        }
        w.finish(&self.ext, out);
    }
}

codec!(RelationSync, MANIFEST_PLAINTEXT_MAX);

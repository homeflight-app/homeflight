//! The maps inside a card (wire.md §3.3 keys 9 to 12).

use crate::Error;
use crate::cbor::{Reader, write_text};
use crate::common::{Ext, Id16, MapWriter, Message, PublicKey, read_map, require};
use crate::limits::RELAY_ORIGIN_MAX;

/// Card key 9: the iroh node.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct IrohNode {
    /// Key 1: iroh node id.
    pub node_id: PublicKey,
    /// Key 2: when the node key was created.
    pub created: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for IrohNode {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut n = IrohNode::default();
        let mut seen = 0u64;
        read_map(r, None, &mut n.ext, |key, r| {
            match key {
                1 => n.node_id = r.fixed()?,
                2 => n.created = r.time()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b110)?;
        Ok(n)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.node_id)
            .uint(2, self.created)
            .finish(&self.ext, out);
    }
}

/// Card key 10: one relay the device listens on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayEntry {
    /// Key 1: relay origin, `https://host[:port]`, 1 to 256 bytes. Not parsed here.
    pub origin: String,
    /// Key 2: mailbox id.
    pub mailbox: Id16,
    /// Key 3: mailbox key for that relay.
    pub mailbox_key: PublicKey,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for RelayEntry {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut e = RelayEntry::default();
        let mut seen = 0u64;
        read_map(r, None, &mut e.ext, |key, r| {
            match key {
                1 => r.text(1, RELAY_ORIGIN_MAX)?.clone_into(&mut e.origin),
                2 => e.mailbox = r.fixed()?,
                3 => e.mailbox_key = r.fixed()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1110)?;
        Ok(e)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .field(1, |o| write_text(o, &self.origin))
            .bytes(2, &self.mailbox)
            .bytes(3, &self.mailbox_key)
            .finish(&self.ext, out);
    }
}

/// Card key 11: present if the device holds envelopes for others.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guardian {
    /// Key 1: largest number of bytes held for others.
    pub max_bytes: u64,
    /// Key 2: longest hold, in seconds.
    pub max_hold: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for Guardian {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut g = Guardian::default();
        let mut seen = 0u64;
        read_map(r, None, &mut g.ext, |key, r| {
            match key {
                1 => g.max_bytes = r.uint()?,
                2 => g.max_hold = r.uint()?,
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
            .uint(1, self.max_bytes)
            .uint(2, self.max_hold)
            .finish(&self.ext, out);
    }
}

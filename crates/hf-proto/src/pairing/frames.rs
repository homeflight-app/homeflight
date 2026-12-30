//! The frames of the rendezvous channel (wire.md §9.3): what the relay sends to a participant, what the
//! participants send each other, and the fragments that carry a `pair-transport` item (§9.5 rule 7).

use super::{read_bool, write_bool};
use crate::Error;
use crate::cbor::{Reader, write_array_head, write_bytes, write_text, write_uint};
use crate::common::{Ext, MapWriter, Message, codec, read_map, require};
use crate::limits::{
    PAIR_FRAGMENT_MAX, PAIR_RELAY_BYTES_MAX, PAIR_TRANSPORT_ITEM_MAX, PAIRING_MESSAGE_MAX,
    PAIRING_PLAINTEXT_MAX,
};

/// Bytes a 1-byte tag, a 2-element array head and a byte string head of at most 2^32 add.
const TAGGED_OVERHEAD: u64 = 1 + 1 + 5;

/// `pair-relay-frame`: a frame from the relay on `WS /v1/pair/...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairRelayFrame {
    /// `[1, {1: nameplate, 2: expires}]`: a code nameplate was allocated (§9.3 rule 1).
    Allocated {
        /// Key 1: nameplate, 3 to 22 bytes.
        nameplate: String,
        /// Key 2: expires.
        expires: u64,
        /// Unknown keys.
        ext: Ext,
    },
    /// `[2, {}]`: the second participant connected.
    PeerJoined(Ext),
    /// `[3, bytes]`: a `pair-msg` from the peer, 1 to 65600 bytes.
    Peer(Vec<u8>),
    /// `[4, {1: code}]`: the channel is closed.
    Closed {
        /// Key 1: why.
        code: Error,
        /// Unknown keys.
        ext: Ext,
    },
}

fn read_allocated(r: &mut Reader<'_>) -> Result<PairRelayFrame, Error> {
    let (mut nameplate, mut expires, mut seen, mut ext) = (String::new(), 0, 0u64, Ext::default());
    read_map(r, None, &mut ext, |key, r| {
        match key {
            1 => r.text(3, 22)?.clone_into(&mut nameplate),
            2 => expires = r.time()?,
            _ => return Ok(false),
        }
        seen |= 1 << key;
        Ok(true)
    })?;
    require(seen, 0b110)?;
    Ok(PairRelayFrame::Allocated {
        nameplate,
        expires,
        ext,
    })
}

fn read_closed(r: &mut Reader<'_>) -> Result<PairRelayFrame, Error> {
    let (mut code, mut ext) = (None, Ext::default());
    read_map(r, None, &mut ext, |key, r| {
        if key != 1 {
            return Ok(false);
        }
        let n = r.uint()?;
        code = Some(Error::from_code(n).unwrap_or(Error::Unknown(n)));
        Ok(true)
    })?;
    Ok(PairRelayFrame::Closed {
        code: code.ok_or(Error::BadRequest)?,
        ext,
    })
}

impl Message for PairRelayFrame {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.array_len(2, 2)?;
        let frame = match r.uint()? {
            1 => read_allocated(r)?,
            2 => {
                let mut ext = Ext::default();
                read_map(r, None, &mut ext, |_, _| Ok(false))?;
                PairRelayFrame::PeerJoined(ext)
            }
            3 => PairRelayFrame::Peer(r.bytes(1, PAIR_RELAY_BYTES_MAX)?.to_vec()),
            4 => read_closed(r)?,
            _ => return Err(Error::BadRequest),
        };
        r.leave();
        Ok(frame)
    }

    fn write(&self, out: &mut Vec<u8>) {
        write_array_head(out, 2);
        match self {
            PairRelayFrame::Allocated {
                nameplate,
                expires,
                ext,
            } => {
                write_uint(out, 1);
                MapWriter::default()
                    .field(1, |o| write_text(o, nameplate))
                    .uint(2, *expires)
                    .finish(ext, out);
            }
            PairRelayFrame::PeerJoined(ext) => {
                write_uint(out, 2);
                MapWriter::default().finish(ext, out);
            }
            PairRelayFrame::Peer(b) => {
                write_uint(out, 3);
                write_bytes(out, b);
            }
            PairRelayFrame::Closed { code, ext } => {
                write_uint(out, 4);
                MapWriter::default().uint(1, code.code()).finish(ext, out);
            }
        }
    }
}

codec!(PairRelayFrame, PAIR_RELAY_BYTES_MAX + TAGGED_OVERHEAD);

/// `pair-msg`: a binary WebSocket message from one participant to the other (§9.3 rule 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairMsg {
    /// `[1, bytes]`: a SPAKE2 message (code only), 33 bytes.
    Spake2([u8; 33]),
    /// `[2, bytes]`: a Noise handshake message, 1 to 65535 bytes.
    Handshake(Vec<u8>),
    /// `[3, bytes]`: a Noise transport message, 1 to 65535 bytes.
    Transport(Vec<u8>),
}

impl Message for PairMsg {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.array_len(2, 2)?;
        let msg = match r.uint()? {
            1 => PairMsg::Spake2(r.fixed()?),
            2 => PairMsg::Handshake(r.bytes(1, PAIRING_MESSAGE_MAX)?.to_vec()),
            3 => PairMsg::Transport(r.bytes(1, PAIRING_MESSAGE_MAX)?.to_vec()),
            _ => return Err(Error::BadRequest),
        };
        r.leave();
        Ok(msg)
    }

    fn write(&self, out: &mut Vec<u8>) {
        write_array_head(out, 2);
        let (tag, bytes): (u64, &[u8]) = match self {
            PairMsg::Spake2(b) => (1, b),
            PairMsg::Handshake(b) => (2, b),
            PairMsg::Transport(b) => (3, b),
        };
        write_uint(out, tag);
        write_bytes(out, bytes);
    }
}

codec!(PairMsg, PAIRING_MESSAGE_MAX + TAGGED_OVERHEAD);

/// `pair-fragment = [last, bytes]`: the plaintext of one Noise transport message (§9.5 rule 7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PairFragment {
    /// True on the final piece of an item.
    pub last: bool,
    /// The piece, 1 to 65000 bytes.
    pub bytes: Vec<u8>,
}

impl Message for PairFragment {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.array_len(2, 2)?;
        let last = read_bool(r)?;
        let bytes = r.bytes(1, PAIR_FRAGMENT_MAX)?.to_vec();
        r.leave();
        Ok(PairFragment { last, bytes })
    }

    fn write(&self, out: &mut Vec<u8>) {
        write_array_head(out, 2);
        write_bool(out, self.last);
        write_bytes(out, &self.bytes);
    }
}

codec!(PairFragment, PAIRING_PLAINTEXT_MAX);

impl PairFragment {
    /// Cuts an encoded `pair-transport` item into pieces of at most 65000 bytes, in order, `last` on the
    /// final one. An empty item gives no piece.
    #[must_use]
    pub fn split(item: &[u8]) -> Vec<PairFragment> {
        #[allow(clippy::cast_possible_truncation)] // 65000 fits any usize
        const PIECE: usize = PAIR_FRAGMENT_MAX as usize;
        let n = item.len().div_ceil(PIECE);
        item.chunks(PIECE)
            .enumerate()
            .map(|(i, c)| PairFragment {
                last: i + 1 == n,
                bytes: c.to_vec(),
            })
            .collect()
    }
}

/// Joins the pieces of one `pair-transport` item, refusing an item above 1 MiB (§9.5 rule 7, §13).
#[derive(Debug, Default)]
pub struct Reassembly {
    buf: Vec<u8>,
}

impl Reassembly {
    /// Adds the next piece and returns the whole item once a piece says `last`.
    ///
    /// # Errors
    /// `BadRequest` when the item would pass 1 MiB.
    pub fn push(&mut self, piece: &PairFragment) -> Result<Option<Vec<u8>>, Error> {
        if (self.buf.len() + piece.bytes.len()) as u64 > PAIR_TRANSPORT_ITEM_MAX {
            return Err(Error::BadRequest);
        }
        self.buf.extend_from_slice(&piece.bytes);
        Ok(piece.last.then(|| core::mem::take(&mut self.buf)))
    }
}

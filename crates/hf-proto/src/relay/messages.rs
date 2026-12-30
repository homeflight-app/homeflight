//! The maps carried by the frames of `WS /v1/live` (wire.md §8.4, §8.6, §8.9).

use super::QuotaStatus;
use super::registration::Registration;
use crate::Error;
use crate::cbor::{Reader, write_array_head, write_bytes};
use crate::common::{
    Ext, Hash32, Id16, MapWriter, Message, PublicKey, Signature, codec, read_map, require,
};
use crate::limits::{
    LIVE_MESSAGE_MAX, QUERY_REPLY_HEAD_MAX, REG_CHALLENGE_MAX, REG_CHALLENGE_MIN,
    TOKEN_HASHES_PER_MESSAGE,
};

/// `challenge`: `{1: nonce, 2: relay time, 3: registration challenge}` (type 1).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveChallenge {
    /// Key 1: nonce for the hello signature.
    pub nonce: [u8; 32],
    /// Key 2: relay time.
    pub time: u64,
    /// Key 3: stateless registration challenge, 16 to 64 bytes, opaque to the device (§8.5 rule 1).
    pub registration: Vec<u8>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for LiveChallenge {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (LiveChallenge::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.nonce = r.fixed()?,
                2 => m.time = r.time()?,
                3 => m.registration = r.bytes(REG_CHALLENGE_MIN, REG_CHALLENGE_MAX)?.to_vec(),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.nonce)
            .uint(2, self.time)
            .bytes(3, &self.registration)
            .finish(&self.ext, out);
    }
}

fn read_hashes(r: &mut Reader<'_>) -> Result<Vec<Hash32>, Error> {
    r.array(0, TOKEN_HASHES_PER_MESSAGE, 33, Reader::fixed)
}

fn write_hashes(out: &mut Vec<u8>, hashes: &[Hash32]) {
    write_array_head(out, hashes.len());
    for h in hashes {
        write_bytes(out, h);
    }
}

/// `hello` (type 2): the mailbox key, its signature and the node proof over `live-hello-tbs`, and what the
/// relay needs to register the mailbox and its token hashes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveHello {
    /// Key 1: mailbox key.
    pub mailbox_key: PublicKey,
    /// Key 2: signature by the mailbox key, domain `homeflight/v1/live-hello`.
    pub sig: Signature,
    /// Key 3: current iroh node id.
    pub node_id: PublicKey,
    /// Key 4: proof of work, when the relay may not know the mailbox.
    pub registration: Option<Registration>,
    /// Key 6: send-token hashes to register, at most 1024.
    pub token_hashes: Option<Vec<Hash32>>,
    /// Key 7: signature by the iroh node key, domain `homeflight/v1/node-proof`.
    pub node_sig: Signature,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

impl Default for LiveHello {
    fn default() -> Self {
        LiveHello {
            mailbox_key: [0; 32],
            sig: [0; 64],
            node_id: [0; 32],
            registration: None,
            token_hashes: None,
            node_sig: [0; 64],
            ext: Ext::default(),
        }
    }
}

impl LiveHello {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            1 => self.mailbox_key = r.fixed()?,
            2 => self.sig = r.fixed()?,
            3 => self.node_id = r.fixed()?,
            4 => self.registration = Some(Registration::read(r)?),
            6 => self.token_hashes = Some(read_hashes(r)?),
            7 => self.node_sig = r.fixed()?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Message for LiveHello {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen, mut ext) = (LiveHello::default(), 0u64, Ext::default());
        read_map(r, Some(&[1, 2, 3, 4, 6, 7]), &mut ext, |key, r| {
            let known = m.read_field(key, r)?;
            if known {
                seen |= 1 << key;
            }
            Ok(known)
        })?;
        m.ext = ext;
        require(seen, 0b1000_1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.bytes(1, &self.mailbox_key)
            .bytes(2, &self.sig)
            .bytes(3, &self.node_id)
            .bytes(7, &self.node_sig);
        if let Some(reg) = &self.registration {
            w.field(4, |o| reg.write(o));
        }
        if let Some(h) = &self.token_hashes {
            w.field(6, |o| write_hashes(o, h));
        }
        w.finish(&self.ext, out);
    }
}

/// `welcome` (type 3): the quota status.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveWelcome {
    /// Key 2: quota status.
    pub quota: QuotaStatus,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for LiveWelcome {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (LiveWelcome::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                2 => m.quota = QuotaStatus::read(r)?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b100)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .field(2, |o| self.quota.write(o))
            .finish(&self.ext, out);
    }
}

/// `token-update = {1: hashes to add, 2: hashes to remove}`: the `tokens` frame (type 4) and the body of
/// `POST /v1/mailbox/{mailbox}/tokens` (§8.10). At most 1024 hashes in each list.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenUpdate {
    /// Key 1: hashes to add.
    pub add: Vec<Hash32>,
    /// Key 2: hashes to remove.
    pub remove: Vec<Hash32>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for TokenUpdate {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (TokenUpdate::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.add = read_hashes(r)?,
                2 => m.remove = read_hashes(r)?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .field(1, |o| write_hashes(o, &self.add))
            .field(2, |o| write_hashes(o, &self.remove))
            .finish(&self.ext, out);
    }
}

codec!(TokenUpdate, LIVE_MESSAGE_MAX);

/// `pipe-offer = {1: transfer, 2: n, 3: length, 4: token hash}` (type 5, §8.6 rule 4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PipeOffer {
    /// Key 1: transfer id.
    pub transfer: Id16,
    /// Key 2: object index.
    pub n: u64,
    /// Key 3: the `Content-Length` of the `PUT`.
    pub length: u64,
    /// Key 4: hash of the send token the sender used.
    pub token_hash: Hash32,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for PipeOffer {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (PipeOffer::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.transfer = r.fixed()?,
                2 => m.n = r.uint()?,
                3 => m.length = r.uint()?,
                4 => m.token_hash = r.fixed()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1_1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.transfer)
            .uint(2, self.n)
            .uint(3, self.length)
            .bytes(4, &self.token_hash)
            .finish(&self.ext, out);
    }
}

/// What a `query` asks for (§8.9 rule 2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum QueryKind {
    /// 1: wake tokens, `GET /v1/wake-token/{mailbox}`.
    #[default]
    WakeToken,
    /// 2: a card, `GET /v1/card/{mailbox}`.
    Card,
}

/// `query = {1: query id, 2: kind, 3: token hash, 4: device id}` (type 6, §8.9).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RelayQuery {
    /// Key 1: query id, echoed in the reply.
    pub id: u64,
    /// Key 2: what is asked.
    pub kind: QueryKind,
    /// Key 3: hash of the requester's send token.
    pub token_hash: Hash32,
    /// Key 4: the device the answer is about (`for`).
    pub device: Id16,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for RelayQuery {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (RelayQuery::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.id = r.uint()?,
                2 => {
                    m.kind = match r.uint()? {
                        1 => QueryKind::WakeToken,
                        2 => QueryKind::Card,
                        _ => return Err(Error::BadRequest),
                    }
                }
                3 => m.token_hash = r.fixed()?,
                4 => m.device = r.fixed()?,
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b1_1110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let kind = match self.kind {
            QueryKind::WakeToken => 1,
            QueryKind::Card => 2,
        };
        MapWriter::default()
            .uint(1, self.id)
            .uint(2, kind)
            .bytes(3, &self.token_hash)
            .bytes(4, &self.device)
            .finish(&self.ext, out);
    }
}

/// `query-reply = {1: query id, 2: kind-2 head}` (type 7): no head when the device will not answer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QueryReply {
    /// Key 1: the id of the `query`.
    pub id: u64,
    /// Key 2: a kind-2 head sealed to the requester, 1 byte to 60 KiB, opaque to the relay.
    pub head: Option<Vec<u8>>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for QueryReply {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (QueryReply::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.id = r.uint()?,
                2 => m.head = Some(r.bytes(1, QUERY_REPLY_HEAD_MAX)?.to_vec()),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b10)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, self.id);
        if let Some(h) = &self.head {
            w.bytes(2, h);
        }
        w.finish(&self.ext, out);
    }
}

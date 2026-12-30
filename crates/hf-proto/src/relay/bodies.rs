//! HTTP bodies of the relay API (wire.md §8.7, §8.8, §8.10, §8.13).

use super::registration::PowParams;
use crate::Error;
use crate::cbor::{Reader, write_array_head, write_text, write_uint};
use crate::common::{Ext, Id16, MapWriter, Message, codec, read_map, require};
use crate::limits::{
    CAPABILITIES_MAX, IROH_RELAY_URL_MAX, MAILBOX_LIST_ITEMS, MAILBOX_LIST_MAX, PUSH_NOTICE_MAX,
    RELAY_SMALL_MAX, RELAY_VERSIONS_MAX, WATCH_REQUEST_MAX,
};
use crate::pairing::{read_bool, write_bool};
use crate::push::{SignedPushKeys, WakeToken, read_wake_token};

/// `limits` of `capabilities` key 6.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Limits {
    /// Key 1: pipe wait, seconds.
    pub pipe_wait: u64,
    /// Key 2: free quota, bytes per day.
    pub free_quota: u64,
    /// Key 5: largest transfer the server mailbox stores, bytes (only with the mailbox enabled).
    pub mailbox_transfer_max: Option<u64>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for Limits {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (Limits::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.pipe_wait = r.uint()?,
                2 => m.free_quota = r.uint()?,
                5 => m.mailbox_transfer_max = Some(r.uint()?),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b110)?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, self.pipe_wait).uint(2, self.free_quota);
        if let Some(v) = self.mailbox_transfer_max {
            w.uint(5, v);
        }
        w.finish(&self.ext, out);
    }
}

/// `capabilities`, the body of `GET /v1/capabilities` (§8.13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    /// Key 1: protocol versions served, 1 to 8.
    pub versions: Vec<u64>,
    /// Key 2: whether `/v1/mailbox/` exists.
    pub mailbox: bool,
    /// Key 3: proof-of-work parameters.
    pub pow: PowParams,
    /// Key 4: the `hf-push` keys (§11.1).
    pub push_keys: SignedPushKeys,
    /// Key 6: limits.
    pub limits: Limits,
    /// Key 7: URL of the deployment's `iroh-relay`.
    pub iroh_relay: Option<String>,
    /// `crit` and unknown keys.
    pub ext: Ext,
}

#[derive(Default)]
struct CapabilityFields {
    versions: Vec<u64>,
    mailbox: bool,
    pow: Option<PowParams>,
    push_keys: Option<SignedPushKeys>,
    limits: Limits,
    iroh_relay: Option<String>,
}

impl CapabilityFields {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            1 => self.versions = r.array(1, RELAY_VERSIONS_MAX, 1, Reader::uint)?,
            2 => self.mailbox = read_bool(r)?,
            3 => self.pow = Some(PowParams::read(r)?),
            4 => self.push_keys = Some(SignedPushKeys::read(r)?),
            6 => self.limits = Limits::read(r)?,
            7 => self.iroh_relay = Some(r.text(1, IROH_RELAY_URL_MAX)?.to_owned()),
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Message for Capabilities {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut f, mut seen, mut ext) = (CapabilityFields::default(), 0u64, Ext::default());
        read_map(r, Some(&[1, 2, 3, 4, 6, 7]), &mut ext, |key, r| {
            let known = f.read_field(key, r)?;
            if known {
                seen |= 1 << key;
            }
            Ok(known)
        })?;
        require(seen, 0b101_1110)?;
        Ok(Capabilities {
            versions: f.versions,
            mailbox: f.mailbox,
            pow: f.pow.ok_or(Error::BadRequest)?,
            push_keys: f.push_keys.ok_or(Error::BadRequest)?,
            limits: f.limits,
            iroh_relay: f.iroh_relay,
            ext,
        })
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.field(1, |o| {
            write_array_head(o, self.versions.len());
            self.versions.iter().for_each(|v| write_uint(o, *v));
        })
        .field(2, |o| write_bool(o, self.mailbox))
        .field(3, |o| self.pow.write(o))
        .field(4, |o| self.push_keys.write(o))
        .field(6, |o| self.limits.write(o));
        if let Some(u) = &self.iroh_relay {
            w.field(7, |o| write_text(o, u));
        }
        w.finish(&self.ext, out);
    }
}

codec!(Capabilities, CAPABILITIES_MAX);

/// `watch-request = {1: expires, 2: self wake token, 3: notice}`, the body of `POST /v1/watch/{mailbox}`
/// (§8.7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchRequest {
    /// Key 1: expires; the relay clamps it to 7 days ahead.
    pub expires: u64,
    /// Key 2: the watcher's self wake token.
    pub token: Option<WakeToken>,
    /// Key 3: a kind-2 head the watcher sealed to itself, 1 to 2700 bytes.
    pub notice: Option<Vec<u8>>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for WatchRequest {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (WatchRequest::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.expires = r.time()?,
                2 => m.token = Some(read_wake_token(r)?),
                3 => m.notice = Some(r.bytes(1, PUSH_NOTICE_MAX)?.to_vec()),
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
        w.uint(1, self.expires);
        if let Some(t) = &self.token {
            w.field(2, |o| t.write(o));
        }
        if let Some(n) = &self.notice {
            w.bytes(3, n);
        }
        w.finish(&self.ext, out);
    }
}

codec!(WatchRequest, WATCH_REQUEST_MAX);

/// `watch-created = {1: watch id, 2: expires}`, the `202` answer to a watch (§8.7).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WatchCreated {
    /// Key 1: watch id.
    pub id: Id16,
    /// Key 2: expires as accepted.
    pub expires: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for WatchCreated {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (WatchCreated::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.id = r.fixed()?,
                2 => m.expires = r.time()?,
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
            .bytes(1, &self.id)
            .uint(2, self.expires)
            .finish(&self.ext, out);
    }
}

codec!(WatchCreated, RELAY_SMALL_MAX);

/// `wake-request = {1: wake token, 2: notice}`, the body of `POST /v1/wake/{mailbox}` (§8.8).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeRequest {
    /// Key 1: the wake token.
    pub token: WakeToken,
    /// Key 2: a kind-2 head carrying a `wake-notice`, 1 to 2700 bytes.
    pub notice: Option<Vec<u8>>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for WakeRequest {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (WakeRequest::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.token = read_wake_token(r)?,
                2 => m.notice = Some(r.bytes(1, PUSH_NOTICE_MAX)?.to_vec()),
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
        w.field(1, |o| self.token.write(o));
        if let Some(n) = &self.notice {
            w.bytes(2, n);
        }
        w.finish(&self.ext, out);
    }
}

codec!(WakeRequest, WATCH_REQUEST_MAX);

/// `mailbox-item = {1: transfer, 2: objects, 3: bytes, 4: deleted at}` (§8.10).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MailboxItem {
    /// Key 1: transfer id.
    pub transfer: Id16,
    /// Key 2: objects stored.
    pub objects: u64,
    /// Key 3: bytes stored.
    pub bytes: u64,
    /// Key 4: when the relay deletes them.
    pub deleted_at: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for MailboxItem {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut seen) = (MailboxItem::default(), 0u64);
        read_map(r, None, &mut m.ext, |key, r| {
            match key {
                1 => m.transfer = r.fixed()?,
                2 => m.objects = r.uint()?,
                3 => m.bytes = r.uint()?,
                4 => m.deleted_at = r.time()?,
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
            .uint(2, self.objects)
            .uint(3, self.bytes)
            .uint(4, self.deleted_at)
            .finish(&self.ext, out);
    }
}

/// `mailbox-list = [* mailbox-item]`, the body of `GET /v1/mailbox/{mailbox}` (§8.10).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MailboxList(pub Vec<MailboxItem>);

impl Message for MailboxList {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        r.array(0, MAILBOX_LIST_ITEMS, 1, MailboxItem::read)
            .map(MailboxList)
    }

    fn write(&self, out: &mut Vec<u8>) {
        write_array_head(out, self.0.len());
        self.0.iter().for_each(|i| i.write(out));
    }
}

codec!(MailboxList, MAILBOX_LIST_MAX);

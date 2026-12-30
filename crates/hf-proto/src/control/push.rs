//! Control messages about wake-ups and push (wire.md §7.2 types 8, 13 and 14).

use super::{enumerated, read_control, read_wake_token, write_raw_items};
use crate::Error;
use crate::cbor::{Reader, write_text};
use crate::common::{Ext, Id16, MapWriter, Message, PublicKey, codec};
use crate::limits::MANIFEST_PLAINTEXT_MAX as MAX;
use crate::limits::{
    NOTICE_MEDIA_TYPE_MAX, PUSH_REGISTRATION_MAX_VALID, PUSH_TOKEN_MAX, PUSH_TOPIC_MAX,
    RELAY_ORIGIN_MAX, WAKE_TOKENS_PER_MESSAGE,
};

/// `wake-tokens` (type 8): 1 to 8 encoded wake tokens.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeTokens {
    /// Key 2: each token as received.
    pub tokens: Vec<Vec<u8>>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for WakeTokens {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = WakeTokens::default();
        read_control(r, 8, 0b100, &mut m.ext, |key, r| {
            if key != 2 {
                return Ok(false);
            }
            m.tokens = r.array(1, WAKE_TOKENS_PER_MESSAGE, 1, read_wake_token)?;
            Ok(true)
        })?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 8)
            .field(2, |o| write_raw_items(o, &self.tokens))
            .finish(&self.ext, out);
    }
}

codec!(WakeTokens, MAX);

/// `wake-notice` (type 13): the encrypted content of a push (§11.4).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WakeNotice {
    /// Key 2: the transfer.
    pub transfer: Id16,
    /// Key 3: file count.
    pub files: u64,
    /// Key 4: total plaintext bytes.
    pub bytes: u64,
    /// Key 5: 1 open the app, 2 fetch from the pipe, 3 fetch from the PC, 4 two taps.
    pub fetch: u64,
    /// Key 6: first file's media type, 1 to 64 bytes.
    pub media_type: Option<String>,
    /// Key 7: whose transfer it is, when a guardian that holds it signs the notice.
    pub sender: Option<PublicKey>,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for WakeNotice {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = WakeNotice::default();
        read_control(r, 13, 0b11_1100, &mut m.ext, |key, r| {
            match key {
                2 => m.transfer = r.fixed()?,
                3 => m.files = r.uint()?,
                4 => m.bytes = r.uint()?,
                5 => m.fetch = enumerated(r, 1..=4)?,
                6 => m.media_type = Some(r.text(1, NOTICE_MEDIA_TYPE_MAX)?.to_owned()),
                7 => m.sender = Some(r.fixed()?),
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        let mut w = MapWriter::default();
        w.uint(1, 13)
            .bytes(2, &self.transfer)
            .uint(3, self.files)
            .uint(4, self.bytes)
            .uint(5, self.fetch);
        if let Some(t) = &self.media_type {
            w.field(6, |o| write_text(o, t));
        }
        if let Some(sender) = &self.sender {
            w.bytes(7, sender);
        }
        w.finish(&self.ext, out);
    }
}

codec!(WakeNotice, MAX);

/// `push-registration` (type 14): lets own PCs mint wake tokens for the phone. Decoding fails when key 9
/// is more than 7 days after key 8.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PushRegistration {
    /// Key 2: 1 APNs, 2 FCM.
    pub service: u64,
    /// Key 3: APNs device token (hex) or FCM registration token, 1 to 512 bytes.
    pub token: String,
    /// Key 4: APNs topic or FCM project id, 1 to 255 bytes.
    pub topic: String,
    /// Key 5: 1 production, 2 sandbox.
    pub environment: u64,
    /// Key 6: mailbox id.
    pub mailbox: Id16,
    /// Key 7: relay origin, 1 to 256 bytes.
    pub relay: String,
    /// Key 8: issued; the newest one wins.
    pub issued: u64,
    /// Key 9: valid until.
    pub valid_until: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl PushRegistration {
    fn read_field(&mut self, key: u64, r: &mut Reader<'_>) -> Result<bool, Error> {
        match key {
            2 => self.service = enumerated(r, 1..=2)?,
            3 => r.text(1, PUSH_TOKEN_MAX)?.clone_into(&mut self.token),
            4 => r.text(1, PUSH_TOPIC_MAX)?.clone_into(&mut self.topic),
            5 => self.environment = enumerated(r, 1..=2)?,
            6 => self.mailbox = r.fixed()?,
            7 => r.text(1, RELAY_ORIGIN_MAX)?.clone_into(&mut self.relay),
            8 => self.issued = r.time()?,
            9 => self.valid_until = r.time()?,
            _ => return Ok(false),
        }
        Ok(true)
    }
}

impl Message for PushRegistration {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut m, mut ext) = (PushRegistration::default(), Ext::default());
        read_control(r, 14, 0b11_1111_1100, &mut ext, |key, r| {
            m.read_field(key, r)
        })?;
        m.ext = ext;
        let last = m.issued.checked_add(PUSH_REGISTRATION_MAX_VALID);
        if last.is_none_or(|l| m.valid_until > l) {
            return Err(Error::BadRequest);
        }
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 14)
            .uint(2, self.service)
            .field(3, |o| write_text(o, &self.token))
            .field(4, |o| write_text(o, &self.topic))
            .uint(5, self.environment)
            .bytes(6, &self.mailbox)
            .field(7, |o| write_text(o, &self.relay))
            .uint(8, self.issued)
            .uint(9, self.valid_until)
            .finish(&self.ext, out);
    }
}

codec!(PushRegistration, MAX);

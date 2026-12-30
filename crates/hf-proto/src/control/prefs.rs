//! Receive preferences (wire.md §7.4, control type 23): what a device does by itself when a note or a
//! file arrives. Between own devices only; a contact never learns them.

use super::read_control;
use crate::Error;
use crate::cbor::Reader;
use crate::common::{Ext, MapWriter, Message, codec};
use crate::limits::MANIFEST_PLAINTEXT_MAX;

/// `receive-prefs` (type 23). All three are `false` until the user turns one on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReceivePrefs {
    /// Key 2: open links by itself.
    pub open_links: bool,
    /// Key 3: copy texts and images.
    pub copy_texts: bool,
    /// Key 4: open files.
    pub open_files: bool,
    /// Key 5: when the user last changed them; the latest wins.
    pub issued: u64,
    /// Unknown keys.
    pub ext: Ext,
}

/// A boolean, which is only `false` (`f4`) or `true` (`f5`) (§2.1 rule 1).
fn read_bool(r: &mut Reader<'_>) -> Result<bool, Error> {
    match r.skip()? {
        [0xf4] => Ok(false),
        [0xf5] => Ok(true),
        _ => Err(Error::BadRequest),
    }
}

fn write_bool(out: &mut Vec<u8>, v: bool) {
    out.push(if v { 0xf5 } else { 0xf4 });
}

impl Message for ReceivePrefs {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = ReceivePrefs::default();
        let mut ext = Ext::default();
        read_control(r, 23, 0b1_1110, &mut ext, |key, r| {
            match key {
                2 => m.open_links = read_bool(r)?,
                3 => m.copy_texts = read_bool(r)?,
                4 => m.open_files = read_bool(r)?,
                5 => m.issued = r.time()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        m.ext = ext;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 23)
            .field(2, |o| write_bool(o, self.open_links))
            .field(3, |o| write_bool(o, self.copy_texts))
            .field(4, |o| write_bool(o, self.open_files))
            .uint(5, self.issued)
            .finish(&self.ext, out);
    }
}

codec!(ReceivePrefs, MANIFEST_PLAINTEXT_MAX);

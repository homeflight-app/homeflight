//! Control messages about devices and relations (wire.md §7.2 types 7, 10, 19 and 24).

use super::read_control;
use crate::Error;
use crate::cbor::{Reader, write_array_head, write_text};
use crate::common::{Ext, Id16, MapWriter, Message, Signed, codec, read_map, require};
use crate::identity::card::{SignedCard, read_signed_card};
use crate::limits::MANIFEST_PLAINTEXT_MAX as MAX;
use crate::limits::{FOLDER_LABEL_MAX, FOLDERS_MAX, GUARDIANS_PER_MESSAGE};

/// `card-update` (type 7): a new signed card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardUpdate {
    /// Key 2.
    pub card: SignedCard,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for CardUpdate {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let (mut card, mut ext) = (Signed::default(), Ext::default());
        read_control(r, 7, 0b100, &mut ext, |key, r| {
            if key != 2 {
                return Ok(false);
            }
            card = read_signed_card(r)?;
            Ok(true)
        })?;
        Ok(CardUpdate { card, ext })
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 7)
            .field(2, |o| self.card.write(o))
            .finish(&self.ext, out);
    }
}

codec!(CardUpdate, MAX);

/// `revoked` (type 10): signed notice of revocation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Revoked {
    /// Key 2: relation id.
    pub relation: Id16,
    /// Key 3: revoked at.
    pub at: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for Revoked {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = Revoked::default();
        read_control(r, 10, 0b1100, &mut m.ext, |key, r| {
            match key {
                2 => m.relation = r.fixed()?,
                3 => m.at = r.time()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 10)
            .bytes(2, &self.relation)
            .uint(3, self.at)
            .finish(&self.ext, out);
    }
}

codec!(Revoked, MAX);

/// `guardians` (type 19): current cards of the sender's owner's guardian PCs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guardians {
    /// Key 2: 0 to 8 signed cards.
    pub cards: Vec<SignedCard>,
    /// Key 3: issued; the latest one wins.
    pub issued: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for Guardians {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = Guardians::default();
        read_control(r, 19, 0b1100, &mut m.ext, |key, r| {
            match key {
                2 => m.cards = r.array(0, GUARDIANS_PER_MESSAGE, 1, read_signed_card)?,
                3 => m.issued = r.time()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 19)
            .field(2, |o| {
                write_array_head(o, self.cards.len());
                self.cards.iter().for_each(|c| c.write(o));
            })
            .uint(3, self.issued)
            .finish(&self.ext, out);
    }
}

codec!(Guardians, MAX);

/// One folder of a `folders` control (wire.md §7.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FolderEntry {
    /// Key 1: folder id.
    pub folder_id: Id16,
    /// Key 2: folder label, 1 to 64 bytes.
    pub label: String,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for FolderEntry {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut f = FolderEntry::default();
        let mut seen = 0u64;
        read_map(r, None, &mut f.ext, |key, r| {
            match key {
                1 => f.folder_id = r.fixed()?,
                2 => r.text(1, FOLDER_LABEL_MAX)?.clone_into(&mut f.label),
                _ => return Ok(false),
            }
            seen |= 1 << key;
            Ok(true)
        })?;
        require(seen, 0b110)?;
        Ok(f)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .bytes(1, &self.folder_id)
            .field(2, |o| write_text(o, &self.label))
            .finish(&self.ext, out);
    }
}

/// `folders` (type 24): a PC's folders as destinations for its owner's other devices.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Folders {
    /// Key 2: 0 to 64 folders, each `folder_id` at most once.
    pub folders: Vec<FolderEntry>,
    /// Key 3: issued; the highest per sending device wins.
    pub issued: u64,
    /// Unknown keys.
    pub ext: Ext,
}

impl Message for Folders {
    fn read(r: &mut Reader<'_>) -> Result<Self, Error> {
        let mut m = Folders::default();
        let mut ext = Ext::default();
        read_control(r, 24, 0b1100, &mut ext, |key, r| {
            match key {
                2 => m.folders = r.array(0, FOLDERS_MAX, 1, FolderEntry::read)?,
                3 => m.issued = r.time()?,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        let mut seen = Vec::with_capacity(m.folders.len());
        for f in &m.folders {
            if seen.contains(&f.folder_id) {
                return Err(Error::BadRequest);
            }
            seen.push(f.folder_id);
        }
        m.ext = ext;
        Ok(m)
    }

    fn write(&self, out: &mut Vec<u8>) {
        MapWriter::default()
            .uint(1, 24)
            .field(2, |o| {
                write_array_head(o, self.folders.len());
                self.folders.iter().for_each(|f| f.write(o));
            })
            .uint(3, self.issued)
            .finish(&self.ext, out);
    }
}

codec!(Folders, MAX);

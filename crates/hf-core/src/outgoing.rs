//! Unfinished sends kept in `<home>/outgoing/<tid>/` until they arrive, so a cut or a killed `send`
//! can go on from where it stopped, with the same transfer.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use hf_crypto::envelope::TagKey;
use hf_proto::common::{Hash32, Id16};
use hf_proto::envelope::header::Head;
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::error::Error;
use crate::fsx::{create_private_dir, create_private_dir_all, private_options, replace};
use crate::state::Home;

mod hold;
mod prune;
mod tell;

pub(crate) use hold::HELD_DIR;
pub(crate) use prune::prune;

/// Folder under the home where the unfinished sends live.
pub const OUTGOING_DIR: &str = "outgoing";

const RECORD: &str = "record.json";
const SPOOL: &str = "spool";
const HEAD: &str = "head";

/// What the record says the transfer is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Stage {
    /// The file is still being sealed; there is no head yet.
    Sealing,
    /// The head exists and the objects can be sent or resumed.
    Sending,
}

/// What `record.json` keeps of a transfer.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Record {
    /// The first file's name in the manifest.
    name: String,
    /// The size of all the files in bytes.
    size: u64,
    /// How many files it carries; a record without it has one.
    #[serde(default = "one")]
    files: u64,
    /// The identity of the device it goes to, hex.
    device: String,
    /// Unix seconds when the transfer was sealed.
    created: u64,
    /// Unix seconds when the envelope expires.
    expires: u64,
    /// Per object: its index, its offset in `spool` and its length.
    objects: Vec<(u64, u64, u64)>,
    /// Objects the transport took: the head first, then the chunks in order.
    delivered: u64,
    /// Whether the transfer can be sent or resumed yet.
    state: Stage,
    /// BLAKE3 of the signed manifest, hex: what an `ack` must name.
    #[serde(default)]
    manifest_hash: Option<String>,
}

fn one() -> u64 {
    1
}

/// One outgoing transfer: its chunk objects, its head and the record of what was delivered.
pub struct Spool {
    dir: PathBuf,
    file: File,
    record: Record,
    head: Option<Vec<u8>>,
    /// Where the next append goes.
    pos: u64,
    /// Told where the send is, when someone lists it.
    tell: Option<tell::Tell>,
    /// See [`Spool::moved`].
    moved: watch::Sender<u64>,
    /// Until the head is stored.
    storing: Option<prune::Storing>,
    /// How many of the objects already taken go again, in case the receiver lost them with a cut.
    pub(crate) overlap: u64,
}

impl Spool {
    /// A new transfer folder with an empty spool, expecting the head to come later.
    ///
    /// # Errors
    /// `Io` and `Json` for the files; `Usage` for a bad folder.
    pub(crate) fn create(
        home: &Home,
        transfer: Id16,
        name: &str,
        size: u64,
        device: &str,
        now: u64,
        expires: u64,
    ) -> Result<Self, Error> {
        let root = home.dir.join(OUTGOING_DIR);
        Self::create_in(&root, transfer, name, size, device, now, expires)
    }

    /// [`Spool::create`] under `root`.
    pub(crate) fn create_in(
        root: &Path,
        transfer: Id16,
        name: &str,
        size: u64,
        device: &str,
        now: u64,
        expires: u64,
    ) -> Result<Self, Error> {
        create_private_dir_all(root)?;
        let dir = root.join(hex::encode(transfer));
        let storing = Some(prune::Storing::new(&dir));
        create_private_dir(&dir)?;
        let file = private_options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(dir.join(SPOOL))?;
        let record = Record {
            name: name.to_owned(),
            size,
            files: one(),
            device: device.to_owned(),
            created: now,
            expires,
            objects: Vec::new(),
            delivered: 0,
            state: Stage::Sealing,
            manifest_hash: None,
        };
        let mut spool = Spool {
            dir,
            file,
            record,
            head: None,
            pos: 0,
            tell: None,
            moved: watch::Sender::new(0),
            storing,
            overlap: 3,
        };
        spool.save()?;
        Ok(spool)
    }

    /// A stored transfer, ready to go on.
    ///
    /// # Errors
    /// `Usage` when there is no such transfer or it never got its head; `Io` and `Json` for bad files.
    pub(crate) fn open(home: &Home, transfer: Id16) -> Result<Self, Error> {
        Self::open_in(&home.dir.join(OUTGOING_DIR), transfer)
    }

    /// [`Spool::open`] under `root`.
    pub(crate) fn open_in(root: &Path, transfer: Id16) -> Result<Self, Error> {
        let id = hex::encode(transfer);
        let dir = root.join(&id);
        let text = fs::read_to_string(dir.join(RECORD)).map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => Error::Usage(format!("no stored send with id {id}")),
            _ => Error::Io(e),
        })?;
        let record: Record = serde_json::from_str(&text)?;
        if record.state != Stage::Sending {
            return Err(Error::Usage(format!(
                "send {id} was cut off before it was ready: send it again"
            )));
        }
        let head = fs::read(dir.join(HEAD))?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dir.join(SPOOL))?;
        let ends = record.objects.iter();
        let ends = ends.map(|(_, offset, len)| offset.saturating_add(*len));
        let pos = ends.max().unwrap_or(0);
        Ok(Spool {
            dir,
            file,
            record,
            head: Some(head),
            pos,
            tell: None,
            moved: watch::Sender::new(0),
            storing: None,
            overlap: 3,
        })
    }

    /// Writes the record by renaming a temporary file, 0600.
    fn save(&mut self) -> Result<(), Error> {
        let tmp = self.dir.join("record.tmp");
        {
            let mut file = private_options()
                .write(true)
                .create(true)
                .truncate(true)
                .open(&tmp)?;
            file.write_all(&serde_json::to_vec(&self.record)?)?;
            file.sync_all()?;
        }
        replace(&tmp, &self.dir.join(RECORD))?;
        Ok(())
    }

    /// Appends `data` to object `n`, starting it when `n` is new (the sealer's sink).
    pub(crate) fn put(&mut self, n: u64, data: &[u8]) -> Result<(), hf_proto::Error> {
        let len = data.len() as u64;
        match self.record.objects.last_mut() {
            Some((last, _, length)) if *last == n => *length += len,
            _ => self.record.objects.push((n, self.pos, len)),
        }
        self.file
            .seek(SeekFrom::Start(self.pos))
            .and_then(|_| self.file.write_all(data))
            .map_err(|_| hf_proto::Error::Internal)?;
        self.pos += len;
        Ok(())
    }

    /// Whether object `n` is in the spool.
    pub(crate) fn has(&self, n: u64) -> bool {
        self.record.objects.iter().any(|(i, ..)| *i == n)
    }

    /// The bytes of the head and the objects.
    pub(crate) fn bytes(&self) -> u64 {
        let head = self.head.as_ref().map_or(0, |head| head.len() as u64);
        head.saturating_add(self.pos)
    }

    /// Appends object `n` and saves the record.
    pub(crate) fn add(&mut self, n: u64, data: &[u8]) -> Result<(), Error> {
        self.put(n, data)?;
        self.file.sync_all()?;
        self.save()
    }

    /// Keeps the number of files; [`Spool::set_head`] stores it.
    pub(crate) fn set_files(&mut self, files: u64) {
        self.record.files = files;
    }

    pub(crate) fn files(&self) -> u64 {
        self.record.files
    }

    /// Keeps the manifest's hash; [`Spool::set_head`] stores it.
    pub(crate) fn set_manifest_hash(&mut self, hash: Hash32) {
        self.record.manifest_hash = Some(hex::encode(hash));
    }

    pub(crate) fn manifest_hash(&self) -> Option<Hash32> {
        let bytes = hex::decode(self.record.manifest_hash.as_deref()?).ok()?;
        bytes.try_into().ok()
    }

    /// Stores the head and marks the transfer ready to send.
    ///
    /// # Errors
    /// `Io` and `Json`.
    pub(crate) fn set_head(&mut self, head: Vec<u8>) -> Result<(), Error> {
        self.file.sync_all()?;
        let mut file = private_options()
            .write(true)
            .create(true)
            .truncate(true)
            .open(self.dir.join(HEAD))?;
        file.write_all(&head)?;
        file.sync_all()?;
        self.head = Some(head);
        self.record.state = Stage::Sending;
        self.save().map(|()| self.storing = None)
    }

    /// Tags the head for a receiver that knows this device by `token`; `false` when it was so.
    pub(crate) fn tag(&mut self, token: [u8; 16]) -> Result<bool, Error> {
        let mut head = Head::decode(&self.head()?)?;
        let tag = TagKey::Token(token).tag(&head.header.transfer_id);
        if tag.to_bytes() == head.header.sender_tag {
            return Ok(false);
        }
        head.header.sender_tag = tag.to_bytes();
        self.set_head(head.encode())?;
        Ok(true)
    }

    /// The head of the transfer.
    ///
    /// # Errors
    /// `Iroh` when the head was not stored yet.
    pub(crate) fn head(&mut self) -> Result<Vec<u8>, Error> {
        self.head
            .clone()
            .ok_or_else(|| Error::Iroh("the send has no head".into()))
    }

    pub(crate) fn len(&self) -> usize {
        self.record.objects.len()
    }

    /// Object `pos` of the transfer: 0 is the head, then the chunks in order.
    ///
    /// # Errors
    /// `Iroh` when there is no such object; `Io` for the spool file.
    pub(crate) fn object_at(&mut self, pos: u64) -> Result<(u64, Vec<u8>), Error> {
        if pos == 0 {
            return Ok((0, self.head()?));
        }
        let index =
            usize::try_from(pos - 1).map_err(|_| Error::Iroh("object outside the spool".into()))?;
        self.object(index)
    }

    /// Object `index` of the spool: its index and its bytes.
    ///
    /// # Errors
    /// `Iroh` when there is no such object; `Io` for the spool file.
    pub(crate) fn object(&mut self, index: usize) -> Result<(u64, Vec<u8>), Error> {
        let (n, offset, length) = *self
            .record
            .objects
            .get(index)
            .ok_or_else(|| Error::Iroh("object outside the spool".into()))?;
        self.file.seek(SeekFrom::Start(offset))?;
        let mut bytes =
            vec![0u8; usize::try_from(length).map_err(|_| Error::Iroh("oversized object".into()))?];
        self.file.read_exact(&mut bytes)?;
        Ok((n, bytes))
    }

    /// Whether the receiver may have some of its chunks and not all.
    pub(crate) fn is_half_there(&self) -> bool {
        self.len() > 1 && self.record.delivered > 1
    }

    pub(crate) fn delivered(&self) -> u64 {
        self.record.delivered
    }

    /// Notes that object `pos` was taken by the transport; true if it is new progress.
    ///
    /// # Errors
    /// `Io` and `Json` when the record cannot be saved.
    pub(crate) fn note(&mut self, pos: u64) -> Result<bool, Error> {
        if pos < self.record.delivered {
            return Ok(false);
        }
        self.record.delivered = pos + 1;
        self.save()?;
        Ok(true)
    }

    pub(crate) fn name(&self) -> &str {
        &self.record.name
    }

    pub(crate) fn size(&self) -> u64 {
        self.record.size
    }

    pub(crate) fn device(&self) -> &str {
        &self.record.device
    }

    pub(crate) fn created(&self) -> u64 {
        self.record.created
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub(crate) fn expires(&self) -> u64 {
        self.record.expires
    }

    /// Deletes the transfer folder once the file arrived.
    ///
    /// # Errors
    /// `Io` when the folder cannot be removed.
    pub(crate) fn remove(self) -> Result<(), Error> {
        let Spool { dir, file, .. } = self;
        drop(file);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests;

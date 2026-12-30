//! What a transfer is opened with, and the directories it may land in: the inbox and the folders.

use std::collections::HashSet;
use std::io::ErrorKind;
use std::path::Path;

use hf_crypto::envelope::PrekeySecret;
use hf_proto::common::{Id16, PublicKey};
use hf_proto::envelope::manifest::Manifest;

use crate::api::Folder;
use crate::error::Error;
use crate::fsx;
use crate::parked;
use crate::permissions::{self, Person, Places, Verdict};

/// The keys and directory a transfer needs to open its head and write its files.
pub struct Context<'a> {
    /// The prekey ring of this device.
    pub prekeys: &'a [(u64, PrekeySecret)],
    /// This device's id.
    pub own: Id16,
    /// The tokens this device issued, with the identities they belong to.
    pub tokens: &'a [(PublicKey, [u8; 16])],
    /// The inbox.
    pub dir: &'a Path,
    /// Where the disk of the inbox is mounted, when it is not the system's.
    pub mount: Option<&'a Path>,
    /// The destination folders a manifest may ask for.
    pub folders: &'a [Folder],
    /// The bytes free on the file system of a directory.
    pub free: &'a (dyn Fn(&Path) -> u64 + Sync),
    /// The paired devices that hold for others: each is told of a finished transfer.
    pub guardians: &'a [PublicKey],
    /// The paired people; every other sender of `tokens` is an own device.
    pub people: &'a [Person],
    /// Where the first sends of people wait for the user's answer.
    pub waiting: &'a Path,
}

impl<'a> Context<'a> {
    /// The inbox and every destination folder.
    pub(crate) fn dirs(&self) -> impl Iterator<Item = &'a Path> + use<'a> {
        let folders = self.folders.iter().map(|f| f.path.as_path());
        let people = self.people.iter();
        let people = people.flat_map(|p| std::iter::once(&p.dir).chain(&p.old));
        let people = people.map(std::path::PathBuf::as_path);
        std::iter::once(self.dir).chain(folders).chain(people)
    }

    /// Whether the disk of `dir` is away: what lands in the empty folder of its place is hidden when
    /// it is back, and the sender still has it.
    pub(super) fn away(&self, dir: &Path) -> bool {
        let mount = self.mount.filter(|mount| dir.starts_with(mount));
        mount.is_some_and(|mount| !fsx::is_mounted(mount))
    }

    /// What the files or the note of `manifest` may do.
    pub(crate) fn verdict(&self, manifest: &Manifest) -> Verdict<'a> {
        let person = self.people.iter().find(|p| p.identity == manifest.sender);
        let Some(person) = person else {
            return Verdict::Accept(self.landing(manifest.folder_id));
        };
        let places = Places {
            inbox: self.dir,
            own: &person.dir,
            folders: self.folders,
        };
        let (kind, folder) = (manifest.kind, manifest.folder_id);
        permissions::allow(&person.device, kind, folder, None, &places)
    }

    /// Where a manifest asking for `folder` lands: that folder while its directory is there, else
    /// the inbox.
    pub(crate) fn landing(&self, folder: Option<Id16>) -> &'a Path {
        let asked = folder.map(hex::encode);
        let found = asked.and_then(|id| self.folders.iter().find(|f| f.id == id));
        let found = found.map(|f| f.path.as_path()).filter(|path| path.is_dir());
        found.unwrap_or(self.dir)
    }

    /// The directory that holds the parked transfer `tid`; the inbox when none does.
    pub(crate) fn parked_in(&self, tid: &Id16) -> &'a Path {
        let found = self.dirs().find(|dir| parked::exists(dir, tid));
        found.unwrap_or(self.dir)
    }

    /// Whether a directory holds the head of `tid`.
    pub(crate) fn is_parked(&self, tid: &Id16) -> bool {
        parked::exists(self.parked_in(tid), tid)
    }

    /// Deletes the files of the parked transfer `tid`, wherever they are.
    pub(crate) fn delete_parked(&self, tid: &Id16) {
        parked::delete(self.parked_in(tid), tid);
    }

    /// [`Self::delete_parked`] for `e`, met when opening it, unless that may pass: on Windows an antivirus or an
    /// indexer may hold one of its files at that moment. A later object or start opens it.
    pub(crate) fn give_up(&self, tid: &Id16, e: &Error) {
        let lasts = [
            ErrorKind::NotFound,
            ErrorKind::InvalidData,
            ErrorKind::UnexpectedEof,
        ];
        if !matches!(e, Error::Io(e) if !lasts.contains(&e.kind())) {
            self.delete_parked(tid);
        }
    }

    /// How many transfers have their head on disk.
    pub(crate) fn parked_count(&self) -> usize {
        let tids: HashSet<Id16> = self.dirs().flat_map(parked::list).collect();
        tids.len()
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::time::{Instant, SystemTime};

    use crate::api::Folder;
    use crate::partial::PARTIAL_DIR;
    use crate::partial::fixture::{Fixture, object};
    use crate::transfers::{Outcome, Transfers};

    #[test]
    fn a_parked_transfer_goes_on_in_its_folder() {
        let mut f = Fixture::new();
        let path = f.dir.join("photos");
        std::fs::create_dir(&path).unwrap();
        f.asks = Some([9; 16]);
        f.folders = vec![Folder {
            id: hex::encode([9; 16]),
            label: "photos".into(),
            path: path.clone(),
        }];
        let data = vec![0x5a; 32 * 1024 * 1024 + 1];
        let (tid, head, chunks) = f.sealed("three.bin", &data);
        let ctx = f.ctx();
        let now = Instant::now();
        let mut t = Transfers::default();
        t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
        let (n, bytes) = &chunks[0];
        t.serve(&object(tid, *n, bytes), &ctx, now).unwrap();
        drop(t);
        assert!(path.join(PARTIAL_DIR).exists());
        assert!(!f.dir.join(PARTIAL_DIR).exists());
        let mut t = Transfers::default();
        assert!(t.start(&ctx, now, SystemTime::now()).dropped.is_empty());
        let mut outcome = None;
        for (n, bytes) in &chunks[1..] {
            outcome = Some(t.serve(&object(tid, *n, bytes), &ctx, now).unwrap());
        }
        assert!(matches!(outcome, Some(Outcome::Done(..))));
        assert_eq!(std::fs::read(path.join("three.bin")).unwrap(), data);
        assert!(!path.join(PARTIAL_DIR).exists());
    }

    /// A link to another disk, or an empty folder in its place, is a mount point with and without its
    /// disk.
    #[cfg(target_os = "linux")]
    #[test]
    fn nothing_lands_in_the_empty_place_of_a_disk() {
        use std::os::unix::fs::symlink;
        let elsewhere = tempfile::TempDir::new_in("/dev/shm").unwrap();
        let mut f = Fixture::new();
        let point = f.dir.join("disk");
        let mount = || symlink(elsewhere.path(), &point).unwrap();
        mount();
        std::fs::create_dir(point.join("photos")).unwrap();
        f.dir = point.join("photos");
        assert_eq!(crate::fsx::mount_of(&f.dir), Some(point.clone()));
        let data = vec![0x5a; 32 * 1024 * 1024 + 1];
        let (tid, head, chunks) = f.sealed("three.bin", &data);
        let (other, other_head, _) = f.sealed("other.bin", b"x");
        let ctx = crate::transfers::Context {
            mount: Some(&point),
            free: &|_| u64::MAX,
            ..f.ctx()
        };
        let now = Instant::now();
        let mut t = Transfers::default();
        t.serve(&object(tid, 0, &head), &ctx, now).unwrap();
        let mut send = |n: usize| {
            let (n, bytes) = &chunks[n];
            t.serve(&object(tid, *n, bytes), &ctx, now).unwrap()
        };
        send(0);
        // It goes, and leaves its empty place.
        std::fs::remove_file(&point).unwrap();
        std::fs::create_dir_all(&f.dir).unwrap();
        assert!(matches!(send(1), Outcome::Refused));
        let begun = Transfers::default().serve(&object(other, 0, &other_head), &ctx, now);
        assert!(matches!(begun, Ok(Outcome::Refused)));
        assert_eq!(std::fs::read_dir(&f.dir).unwrap().count(), 0);
        // It is back, and what was half here goes on.
        std::fs::remove_dir_all(&point).unwrap();
        mount();
        for n in 1..chunks.len() {
            send(n);
        }
        assert_eq!(std::fs::read(f.dir.join("three.bin")).unwrap(), data);
    }
}

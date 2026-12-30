//! The invites this home used (§9.2 rule 4).

use std::fs;
use std::io::Write;
use std::path::PathBuf;

use hf_pairing::UsedInvites;

use crate::fsx::{private_options, sync_dir};

/// The invites already used, one hex nameplate per line: the file lives until they expire.
#[derive(Debug, Clone)]
pub struct Used {
    pub(super) path: PathBuf,
}

impl UsedInvites for Used {
    fn is_used(&self, nameplate: &[u8; 16]) -> bool {
        let hex = hex::encode(nameplate);
        match fs::read_to_string(&self.path) {
            Ok(text) => text.lines().any(|line| line.trim() == hex),
            // A store that cannot be read fails closed: refusing an invite is the safe side.
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    fn mark_used(&mut self, nameplate: &[u8; 16]) -> Result<(), hf_proto::Error> {
        // On the disk before the message it guards leaves (§9.2 rule 4).
        let write = || {
            let new = !self.path.exists();
            let mut file = private_options()
                .append(true)
                .create(true)
                .open(&self.path)?;
            writeln!(file, "{}", hex::encode(nameplate))?;
            file.sync_all()?;
            match self.path.parent() {
                Some(dir) if new => sync_dir(dir),
                _ => Ok(()),
            }
        };
        write().map_err(|_: std::io::Error| hf_proto::Error::Internal)
    }
}

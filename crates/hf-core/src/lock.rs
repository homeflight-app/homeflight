//! One command per home: `send`, `receive`, `relay set` and pairing hold an exclusive lock on it.

use std::fs::File;
use std::path::Path;
use std::time::Duration;

use crate::error::Error;
use crate::fsx::{private_options, try_lock};

/// The home lock, released when this value is dropped.
pub struct Lock {
    _file: File,
}

impl Lock {
    /// Takes the exclusive lock on `home`, or fails when another command holds it.
    ///
    /// # Errors
    /// `Usage` when another homeflight command is using the home; `Io` when `lock` cannot be opened.
    pub fn take(home: &Path) -> Result<Self, Error> {
        // A notification extension takes it for an instant, to see whether the app runs.
        for _ in 0..20 {
            if let Ok(lock) = Self::take_now(home) {
                return Ok(lock);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        Self::take_now(home)
    }

    /// [`Lock::take`], trying once.
    pub(crate) fn take_now(home: &Path) -> Result<Self, Error> {
        std::fs::create_dir_all(home)?;
        let file = private_options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(home.join("lock"))?;
        if try_lock(&file)? {
            Ok(Lock { _file: file })
        } else {
            Err(Error::Usage(
                "another hf-cli command is using this home (is `receive` running? stop it first)"
                    .into(),
            ))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_second_command_on_the_same_home_fails_and_the_lock_is_private() {
        let tmp = tempfile::TempDir::new().unwrap();
        let home = tmp.path();
        let first = Lock::take(home).unwrap();
        if let Some(mode) = crate::fsx::mode(&home.join("lock")) {
            assert_eq!(mode, 0o600);
        }
        let text = Lock::take(home).err().unwrap().to_string();
        assert!(
            text.contains("another hf-cli command is using this home"),
            "{text}"
        );
        drop(first);
        Lock::take(home).unwrap();
    }
}

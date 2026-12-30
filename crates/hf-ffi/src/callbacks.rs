//! What the shell implements, and its adapters to the engine's traits.
//!
//! Every method returns a `Result`, so that whatever the shell throws becomes an error here instead of a
//! panic. What it threw is dropped: it may hold a path or a secret.

#![deny(unsafe_code)]

use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};

use hf_core::api::{Event, EventSink, SurfaceState};
use hf_core::vault::KeyVault;
use zeroize::Zeroizing;

use crate::types::{FfiError, FfiEvent};

/// The system's key store.
#[uniffi::export(callback_interface)]
pub trait VaultCallback: Send + Sync {
    /// The 32-byte master key, made on first use.
    ///
    /// # Errors
    /// When the key cannot be read or made.
    fn master_key(&self) -> Result<Vec<u8>, FfiError>;
}

/// Where the shell hears of changes.
#[uniffi::export(callback_interface)]
pub trait EventCallback: Send + Sync {
    /// Called after a change is saved.
    ///
    /// # Errors
    /// The engine ignores them.
    fn on_event(&self, event: FfiEvent) -> Result<(), FfiError>;
}

/// What the shell's screen is like now.
#[uniffi::export(callback_interface)]
pub trait SurfaceCallback: Send + Sync {
    /// Whether the screen is locked; an error counts as locked.
    ///
    /// # Errors
    /// When the shell cannot tell.
    fn locked(&self) -> Result<bool, FfiError>;
    /// Whether the app is in front; an error counts as not.
    ///
    /// # Errors
    /// When the shell cannot tell.
    fn focused(&self) -> Result<bool, FfiError>;
}

/// Calls the shell; a panic on the way is an error too.
pub(crate) fn call<T>(callback: impl FnOnce() -> Result<T, FfiError>) -> Result<T, FfiError> {
    catch_unwind(AssertUnwindSafe(callback)).unwrap_or_else(|_| Err(FfiError::callback()))
}

pub(crate) struct Vault(pub(crate) Box<dyn VaultCallback>);

impl KeyVault for Vault {
    fn master_key(&self) -> Result<[u8; 32], hf_core::Error> {
        let failed = || io::Error::other("the key vault failed");
        let key = Zeroizing::new(call(|| self.0.master_key()).map_err(|_| failed())?);
        key.as_slice().try_into().map_err(|_| failed().into())
    }
}

pub(crate) struct Events(pub(crate) Box<dyn EventCallback>);

impl EventSink for Events {
    fn on_event(&self, event: Event) {
        // The change is saved already: there is nothing to undo if the shell fails.
        let _ = call(|| self.0.on_event(event.into()));
    }
}

/// A phone or a tablet.
pub(crate) struct Surface(pub(crate) Box<dyn SurfaceCallback>);

impl SurfaceState for Surface {
    fn locked(&self) -> bool {
        call(|| self.0.locked()).unwrap_or(true)
    }

    fn focused(&self) -> bool {
        call(|| self.0.focused()).unwrap_or(false)
    }

    fn phone(&self) -> bool {
        true
    }
}

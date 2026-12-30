//! What only the engine's own tests call; a release build has none of it.

use super::Core;
use crate::error::Error;
use crate::state::{State, Store};

impl Core {
    /// Changes the saved state as a test needs it, under the lock of changes, so that no save of this
    /// core's loses it or is lost to it. Silent: no loop is told and no event is sent.
    ///
    /// # Errors
    /// `Usage` when the state cannot be opened or saved; `Io` and `Json`.
    #[doc(hidden)]
    pub async fn edit_state(&self, change: impl FnOnce(&mut State) + Send) -> Result<(), Error> {
        let _changes = self.inner.changes.lock().await;
        let mut state = self.inner.store.load()?;
        change(&mut state);
        self.inner.store.save(&state)
    }
}

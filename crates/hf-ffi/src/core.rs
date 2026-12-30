//! `HfCore`: each method is the call of the same name in `hf-core`.

#![deny(unsafe_code)]

use std::path::PathBuf;
use std::sync::Arc;

use hf_core::api::{Core, Options};

use crate::callbacks::{EventCallback, Events, Surface, SurfaceCallback, Vault, VaultCallback};
use crate::stream::{self, FfiFile};
use crate::types::{
    self, Destination, DeviceInfo, Diagnostics, FfiError, Forecast, Invitation, LanAnnouncement,
    NoteInput, NoteView, PairStart, PushService, PushShown, RelayConfig, Settings, Transfer,
};

/// The engine of one home.
#[derive(uniffi::Object)]
pub struct HfCore {
    pub(crate) core: Core,
}

#[uniffi::export]
impl HfCore {
    /// Locks `home`, making it and its identity on first use. `platform` is 4 (iOS), 5 (`iPadOS`),
    /// 6 (Android) or 7 (an Android tablet); received files go to `inbox`.
    ///
    /// # Errors
    /// As `Core::open`; `usage` for an unknown platform.
    #[uniffi::constructor]
    pub fn open(
        home: String,
        inbox: String,
        platform: i64,
        vault: Box<dyn VaultCallback>,
        events: Box<dyn EventCallback>,
        surface: Box<dyn SurfaceCallback>,
    ) -> Result<Arc<HfCore>, FfiError> {
        let core = Core::open(Options {
            home: home.into(),
            inbox: inbox.into(),
            platform: types::platform(platform)?,
            vault: Arc::new(Vault(vault)),
            events: Arc::new(Events(events)),
            surface: Arc::new(Surface(surface)),
        })?;
        Ok(Arc::new(HfCore { core }))
    }

    /// This device.
    #[must_use]
    pub fn device(&self) -> DeviceInfo {
        self.core.device().into()
    }

    /// What to register in Bonjour now; `None` while not listening. A `Device` event says to ask again.
    #[must_use]
    pub fn lan_announcement(&self) -> Option<LanAnnouncement> {
        self.core.lan_announcement().map(Into::into)
    }

    /// The app found `instance` at these `ip:port` or `[v6]:port`; none means it is gone.
    #[allow(clippy::needless_pass_by_value)] // UniFFI hands over owned values
    pub fn lan_found(&self, instance: String, addresses: Vec<String>) {
        self.core.lan_found(&instance, &addresses);
    }

    /// The user's choices.
    #[must_use]
    pub fn settings(&self) -> Settings {
        self.core.settings().into()
    }

    /// Counters and the state of the connection.
    #[must_use]
    pub fn diagnostics(&self) -> Diagnostics {
        self.core.diagnostics().into()
    }

    /// Where files can be sent, the latest used first.
    #[must_use]
    pub fn destinations(&self) -> Vec<Destination> {
        let all = self.core.destinations();
        all.into_iter().map(Into::into).collect()
    }

    /// The invitations by link that still wait, oldest first.
    #[must_use]
    pub fn invitations(&self) -> Vec<Invitation> {
        let all = self.core.invitations();
        all.into_iter().map(Into::into).collect()
    }

    /// Sends and receives, newest first.
    #[must_use]
    pub fn transfers(&self) -> Vec<Transfer> {
        let all = self.core.transfers();
        all.into_iter().map(Into::into).collect()
    }

    /// The checked URL of a received link note.
    #[must_use]
    #[allow(clippy::needless_pass_by_value)] // UniFFI hands over owned values
    pub fn note_link(&self, id: String) -> Option<String> {
        self.core.note_link(&id)
    }

    /// The user's answer to the emojis of a pairing.
    #[allow(clippy::needless_pass_by_value)]
    pub fn pair_confirm(&self, id: String, accepted: bool) {
        self.core.pair_confirm(&id, accepted);
    }

    /// Ends a pairing with nothing stored.
    #[allow(clippy::needless_pass_by_value)]
    pub fn pair_cancel(&self, id: String) {
        self.core.pair_cancel(&id);
    }
}

#[uniffi::export(async_runtime = "tokio")]
impl HfCore {
    /// Renames this device.
    ///
    /// # Errors
    /// As `Core::set_name`.
    pub async fn set_name(&self, name: String) -> Result<(), FfiError> {
        Ok(self.core.set_name(&name).await?)
    }

    /// Registers with a relay and keeps it.
    ///
    /// # Errors
    /// As `Core::set_relay`.
    pub async fn set_relay(&self, relay: RelayConfig) -> Result<(), FfiError> {
        Ok(self.core.set_relay(relay.into()).await?)
    }

    /// Saves the user's choices.
    ///
    /// # Errors
    /// As `Core::set_settings`.
    pub async fn set_settings(&self, settings: Settings) -> Result<(), FfiError> {
        Ok(self.core.set_settings(settings.into()).await?)
    }

    /// Starts receiving and sending in the background; when they run, looks now at the relay, the network and
    /// what waits. For each time the app comes to the front or the system gives it a network.
    pub async fn start(&self) {
        self.core.start().await;
    }

    /// Ends what `start` started.
    pub async fn stop(&self) {
        self.core.stop().await;
    }

    /// Calls a destination's device `name`, on this device only.
    ///
    /// # Errors
    /// As `Core::rename_destination`.
    pub async fn rename_destination(&self, id: String, name: String) -> Result<(), FfiError> {
        Ok(self.core.rename_destination(&id, &name).await?)
    }

    /// Removes the pair with a destination's device.
    ///
    /// # Errors
    /// As `Core::remove_destination`.
    pub async fn remove_destination(&self, id: String) -> Result<(), FfiError> {
        Ok(self.core.remove_destination(&id).await?)
    }

    /// Starts a pairing and returns its id; what happens then comes as events.
    ///
    /// # Errors
    /// As `Core::pair_start`.
    pub async fn pair_start(&self, start: PairStart) -> Result<String, FfiError> {
        Ok(self.core.pair_start(start.into()).await?)
    }

    /// The user's answer to [`FfiEvent::FirstSend`](crate::FfiEvent::FirstSend) `id`.
    ///
    /// # Errors
    /// As `Core::accept_first`.
    pub async fn accept_first(&self, id: String, accept: bool) -> Result<(), FfiError> {
        Ok(self.core.accept_first(&id, accept).await?)
    }

    /// What a send of `bytes` to `to` would do.
    ///
    /// # Errors
    /// `usage` for a negative size; otherwise as `Core::forecast`.
    pub async fn forecast(&self, to: String, bytes: i64) -> Result<Forecast, FfiError> {
        let bytes = u64::try_from(bytes).map_err(|_| FfiError::size())?;
        Ok(self.core.forecast(&to, bytes).await?.into())
    }

    /// Seals the files, reading each through its reader, and returns the transfer id. It ends once
    /// all of them are read; the transfer is listed, and can be cancelled, from the start.
    ///
    /// # Errors
    /// `usage` for a negative size; otherwise as `Core::send_files`, `io` for a reader that failed.
    pub async fn send_files(&self, to: String, files: Vec<FfiFile>) -> Result<String, FfiError> {
        let files = files.into_iter().map(stream::source);
        let files = files.collect::<Result<Vec<_>, _>>()?;
        Ok(self.core.send_files(&to, files).await?)
    }

    /// Sends a link or a text and returns the transfer id.
    ///
    /// # Errors
    /// As `Core::send_note`.
    pub async fn send_note(&self, to: String, note: NoteInput) -> Result<String, FfiError> {
        Ok(self.core.send_note(&to, note.into()).await?)
    }

    /// Withdraws a send that has not ended.
    ///
    /// # Errors
    /// As `Core::cancel`.
    pub async fn cancel(&self, id: String) -> Result<(), FfiError> {
        Ok(self.core.cancel(&id).await?)
    }

    /// Forgets the transfers that ended, and tells [`FfiEvent::History`](crate::FfiEvent::History). No file is
    /// touched. Something received stays until [`HfCore::received_stored`].
    ///
    /// # Errors
    /// As `Core::clear_history`.
    pub async fn clear_history(&self) -> Result<(), FfiError> {
        Ok(self.core.clear_history().await?)
    }

    /// Makes a failed or expired send again and returns the new transfer id.
    ///
    /// # Errors
    /// As `Core::retry`.
    pub async fn retry(&self, id: String) -> Result<String, FfiError> {
        Ok(self.core.retry(&id).await?)
    }

    /// Keeps the token of the platform's push service.
    ///
    /// # Errors
    /// As `Core::set_push_token`.
    pub async fn set_push_token(
        &self,
        service: PushService,
        token: String,
        topic: String,
        sandbox: bool,
    ) -> Result<(), FfiError> {
        let service = service.into();
        let kept = self.core.set_push_token(service, &token, &topic, sandbox);
        Ok(kept.await?)
    }

    /// Forgets that token: notifications were turned off, so nothing wakes this device any more.
    ///
    /// # Errors
    /// As `Core::clear_push_token`.
    pub async fn clear_push_token(&self) -> Result<(), FfiError> {
        Ok(self.core.clear_push_token().await?)
    }

    /// What a push shows, whose `hf` field is `payload` (wire §11.4).
    pub async fn on_push(&self, payload: Vec<u8>) -> PushShown {
        self.core.on_push(&payload).await.into()
    }

    /// Receives for at most `seconds` and returns how many transfers arrived complete meanwhile. It
    /// ends sooner after a while with nothing to receive, and stops the service again unless `start`
    /// was called.
    pub async fn receive_now(&self, seconds: u32) -> u32 {
        self.core.receive_now(seconds).await
    }

    /// Runs the send queue for at most `seconds`, as after a [`PushShown::Notice`] with
    /// `mine` and no `tap`, and returns how many sends were delivered meanwhile.
    pub async fn send_now(&self, seconds: u32) -> u32 {
        self.core.send_now(seconds).await
    }

    /// The shell moved what arrived as `id` out of the inbox: the transfer has no `path` any more.
    pub async fn received_stored(&self, id: String) {
        self.core.received_stored(&id).await;
    }
}

/// What a push shows when this process cannot open a [`HfCore`], such as the iPhone's notification
/// extension while the app runs. It reads `home` as `open` does, takes no lock, writes nothing and
/// opens no connection; it returns within 2 s, with [`PushShown::Fixed`] for anything that goes wrong.
#[uniffi::export(async_runtime = "tokio")]
pub async fn push_shown(
    home: String,
    vault: Box<dyn VaultCallback>,
    payload: Vec<u8>,
) -> PushShown {
    let vault = Arc::new(Vault(vault));
    hf_core::api::push_shown(PathBuf::from(home), vault, payload)
        .await
        .into()
}

/// What [`receive_small`] did.
#[derive(uniffi::Record)]
pub struct SmallResult {
    /// What to show.
    pub shown: PushShown,
    /// The files it stored, complete.
    pub stored: Vec<String>,
    /// The link or the text it took.
    pub note: Option<NoteView>,
    /// The transfer of `stored` or of `note`.
    pub id: Option<String>,
}

/// [`push_shown`] for the iPhone's notification extension, which also downloads a small send into
/// `inbox`, or takes a link or a text, while the app is not running, within `seconds` and `memory_limit` bytes.
///
/// # Errors
/// `usage` for a negative `memory_limit`.
#[uniffi::export(async_runtime = "tokio")]
pub async fn receive_small(
    home: String,
    inbox: String,
    vault: Box<dyn VaultCallback>,
    payload: Vec<u8>,
    seconds: u32,
    memory_limit: i64,
) -> Result<SmallResult, FfiError> {
    let memory_limit = u64::try_from(memory_limit).map_err(|_| FfiError::size())?;
    let vault = Arc::new(Vault(vault));
    let (home, inbox) = (PathBuf::from(home), PathBuf::from(inbox));
    let done =
        hf_core::api::receive_small(home, inbox, vault, payload, seconds, memory_limit).await;
    let stored = done.stored.into_iter();
    Ok(SmallResult {
        shown: done.shown.into(),
        stored: stored.map(|p| p.to_string_lossy().into_owned()).collect(),
        note: done.note.map(Into::into),
        id: done.id,
    })
}

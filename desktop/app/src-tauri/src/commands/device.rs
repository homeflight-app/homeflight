//! This device: each command is a plain method of [`AppState`], and its Tauri wrapper.

use hf_core::api::RelayConfig;
use serde::{Deserialize, Serialize};
use tauri::State;

use super::CommandError;
use crate::state::AppState;

/// `DeviceInfo` of `types.ts`.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    /// The name other devices see.
    pub name: String,
    /// 16 hex digits.
    pub identity: String,
    /// The platform (wire §3.3 key 4).
    pub platform: u64,
    /// `None` without a relay.
    pub relay_url: Option<String>,
}

/// `RelayConfig` of `types.ts`.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayArg {
    url: String,
    dev: bool,
    pin_cert: Option<Vec<u8>>,
    iroh_relay: Option<String>,
    iroh_pin_cert: Option<Vec<u8>>,
}

impl AppState {
    /// This device.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn device(&self) -> Result<Device, CommandError> {
        let device = self.core()?.device();
        Ok(Device {
            name: device.name,
            identity: device.identity,
            platform: device.platform,
            relay_url: device.relay_url,
        })
    }

    /// Renames this device.
    ///
    /// # Errors
    /// Those of `Core::set_name`.
    pub async fn set_name(&self, name: &str) -> Result<(), CommandError> {
        Ok(self.held().await?.set_name(name).await?)
    }

    /// Changes the relay.
    ///
    /// # Errors
    /// Those of [`AppState::change_relay`].
    pub async fn set_relay(&self, relay: RelayArg) -> Result<(), CommandError> {
        let relay = RelayConfig {
            url: relay.url,
            dev: relay.dev,
            pin_cert: relay.pin_cert,
            iroh_relay: relay.iroh_relay,
            iroh_pin_cert: relay.iroh_pin_cert,
        };
        self.change_relay(relay).await
    }
}

/// [`AppState::device`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn device(state: State<'_, AppState>) -> Result<Device, CommandError> {
    state.device()
}

/// [`AppState::set_name`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn set_name(state: State<'_, AppState>, name: String) -> Result<(), CommandError> {
    state.set_name(&name).await
}

/// [`AppState::set_relay`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn set_relay(state: State<'_, AppState>, relay: RelayArg) -> Result<(), CommandError> {
    state.set_relay(relay).await
}

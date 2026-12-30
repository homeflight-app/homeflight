//! Pairing.

use hf_core::api::{InviteBy, PairStart as Engine};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{Manager, State, Window, WindowEvent};

use super::CommandError;
use crate::events::step_json;
use crate::state::AppState;

/// `PairStart` of `types.ts`.
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PairStart {
    /// Show a link to another device of this user.
    InviteOwnQr,
    /// Show a code.
    InviteOwnCode,
    /// Join with a link.
    JoinLink {
        /// The link.
        link: String,
        /// It came from this app's camera.
        scanned: bool,
    },
    /// Join with a code.
    JoinCode {
        /// The code.
        code: String,
    },
    /// Join with the numbers another person gives.
    JoinPersonCode {
        /// The code.
        code: String,
    },
    /// Invite another person.
    InvitePerson {
        /// How they get it.
        by: By,
        /// The id of the folder where what they send goes.
        folder: Option<String>,
        /// What the user calls them.
        name_hint: String,
    },
}

/// `InviteBy` of `types.ts`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum By {
    /// A QR code.
    Qr,
    /// A link.
    Link,
    /// Numbers.
    Code,
}

/// `Invitation` of `types.ts`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Invitation {
    id: String,
    name_hint: String,
    link: String,
    expires: u64,
}

impl From<PairStart> for Engine {
    fn from(start: PairStart) -> Self {
        match start {
            PairStart::InviteOwnQr => Engine::InviteOwnQr,
            PairStart::InviteOwnCode => Engine::InviteOwnCode,
            PairStart::JoinLink { link, scanned } => Engine::JoinLink { link, scanned },
            PairStart::JoinCode { code } => Engine::JoinCode(code),
            PairStart::JoinPersonCode { code } => Engine::JoinPersonCode(code),
            PairStart::InvitePerson {
                by,
                folder,
                name_hint,
            } => Engine::InvitePerson {
                by: match by {
                    By::Qr => InviteBy::Qr,
                    By::Link => InviteBy::Link,
                    By::Code => InviteBy::Code,
                },
                folder,
                name_hint,
            },
        }
    }
}

impl AppState {
    /// Starts a pairing and returns its id; its steps arrive as events.
    ///
    /// # Errors
    /// Those of `Core::pair_start`.
    pub async fn pair_start(&self, start: PairStart) -> Result<String, CommandError> {
        self.adding.notify_one();
        // A link brings its own relay.
        if !matches!(start, PairStart::JoinLink { .. }) {
            Box::pin(self.need_relay()).await?;
        }
        let core = self.held().await?;
        let name = match &start {
            PairStart::InvitePerson {
                by: By::Link,
                name_hint,
                ..
            } => Some(name_hint.clone()),
            _ => None,
        };
        let joins = matches!(
            &start,
            PairStart::JoinLink { .. }
                | PairStart::JoinCode { .. }
                | PairStart::JoinPersonCode { .. }
        );
        let id = core.pair_start(start.into()).await?;
        self.pairings.started(&id);
        if joins {
            self.pairings.joined(&id);
        }
        if let Some(name) = name {
            self.pairings.named(id.clone(), name);
        }
        Ok(id)
    }

    /// The invitations by link that still wait.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn invitations(&self) -> Result<Vec<Invitation>, CommandError> {
        let all = self.core()?.invitations().into_iter();
        let all = all.map(|i| Invitation {
            id: i.id,
            name_hint: i.name_hint,
            link: i.link,
            expires: i.expires,
        });
        Ok(all.collect())
    }

    /// Takes the names of the invitations by link of an earlier run, before anyone opens one.
    pub fn recall_invited(&self) {
        for i in self.core().map(|c| c.invitations()).unwrap_or_default() {
            self.pairings.named(i.id, i.name_hint);
        }
    }

    /// The name typed for the invitation by link `id`, also once it is opened.
    #[must_use]
    pub fn invited(&self, id: &str) -> Option<String> {
        self.pairings.name(id)
    }

    /// `PairNews` of `types.ts`, for a page that listens already.
    #[must_use]
    pub fn pair_news(&self) -> Value {
        let news = self.pairings.news();
        let steps = news.steps.iter();
        let steps = steps.map(
            |(id, step, inviter)| json!({ "id": id, "step": step_json(step), "inviter": inviter }),
        );
        let expired = news.expired.into_iter().map(|(id, name_hint)| Invitation {
            id,
            name_hint,
            link: String::new(),
            expires: 0,
        });
        json!({
            "answered": news.answered,
            "steps": steps.collect::<Vec<_>>(),
            "expired": expired.collect::<Vec<_>>(),
        })
    }

    /// The window is gone, and its page with it.
    pub fn window_gone(&self) {
        self.pairings.window_gone();
    }

    /// The user's answer to the emojis.
    ///
    /// # Errors
    /// When the engine is not open.
    pub fn pair_confirm(&self, id: &str, accepted: bool) -> Result<(), CommandError> {
        let core = self.core()?;
        // First: the end may come at once.
        self.pairings.answered(id, accepted);
        core.pair_confirm(id, accepted);
        Ok(())
    }

    /// # Errors
    /// When the engine is not open.
    pub fn pair_cancel(&self, id: &str) -> Result<(), CommandError> {
        self.core()?.pair_cancel(id);
        self.pairings.cancelled(id);
        Ok(())
    }
}

/// [`AppState::pair_start`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn pair_start(
    state: State<'_, AppState>,
    start: PairStart,
) -> Result<String, CommandError> {
    state.pair_start(start).await
}

/// [`AppState::pair_confirm`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn pair_confirm(
    state: State<'_, AppState>,
    id: String,
    accepted: bool,
) -> Result<(), CommandError> {
    state.pair_confirm(&id, accepted)
}

/// [`AppState::pair_cancel`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn pair_cancel(state: State<'_, AppState>, id: String) -> Result<(), CommandError> {
    state.pair_cancel(&id)
}

/// [`AppState::invitations`].
///
/// # Errors
/// As there.
#[tauri::command]
pub async fn invitations(state: State<'_, AppState>) -> Result<Vec<Invitation>, CommandError> {
    state.invitations()
}

/// [`AppState::pair_news`].
#[tauri::command]
#[must_use]
pub async fn pair_news(app: tauri::AppHandle) -> Value {
    app.state::<AppState>().pair_news()
}

/// Tells the pairings when the window goes.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    crate::theme::on_window_event(window, event);
    if let (WindowEvent::Destroyed, Some(state)) = (event, window.try_state::<AppState>()) {
        state.window_gone();
    }
}

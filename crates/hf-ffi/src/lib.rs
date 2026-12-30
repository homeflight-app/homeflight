//! The engine for Kotlin and Swift: `hf-core`'s interface, converted and nothing else.

#[cfg(all(target_os = "android", feature = "iroh"))]
mod android;
mod callbacks;
mod core;
mod stream;
mod system;
mod types;

pub use callbacks::{EventCallback, SurfaceCallback, VaultCallback};
pub use core::{HfCore, SmallResult, push_shown, receive_small};
pub use stream::{ByteSourceCallback, FfiFile};
pub use system::{HttpHeader, HttpRequest};
pub use types::{
    Act, Action, Destination, DestinationKind, DeviceInfo, Diagnostics, Direction, FailReason,
    FfiError, FfiEvent, Forecast, Invitation, InviteBy, LanAnnouncement, NoteInput, NoteView,
    PairFailure, PairStart, PairingStep, Phrase, PushService, PushShown, RelayConfig, SendState,
    Settings, Transfer, WaitReason,
};

uniffi::setup_scaffolding!();

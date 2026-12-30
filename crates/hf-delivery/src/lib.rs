//! What happens when a note or a file arrives: file kinds and the pure decision function.

mod kind;
pub mod phrase;
pub mod plan;
mod received;
pub mod state;

pub use kind::{FileKind, classify};
pub use phrase::{Phrase, forecast};
pub use plan::{
    Arrival, Block, Duty, GuardianState, MAX_WAIT, PREKEY_LIFE, Plan, PlanInput, Presence,
    Recipient, RelayCaps, Route, SenderContext, SenderKind, TOO_BIG, TargetKind,
};
pub use received::{
    Act, Action, CODE_CLEAR_AFTER, Content, Input, MAX_AUTO_PER_MINUTE, Origin, Surface, TRUST_AGE,
    decide,
};
pub use state::{FailReason, SendState, WaitReason, state_phrase};

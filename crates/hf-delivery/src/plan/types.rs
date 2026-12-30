//! The types of `plan()`: what the sender knows before touching, and what it promises.
//! Plain data, no I/O and no clock.

/// Where the send starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SenderKind {
    /// The desktop app.
    Desktop,
    /// The Android app.
    Android,
    /// The iOS app.
    IosApp,
    /// The iOS share extension.
    IosExtension,
}

/// The sender and the time `plan()` sees.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderContext {
    /// Which app is sending.
    pub kind: SenderKind,
    /// Current time, in seconds since the Unix epoch.
    pub now: u64,
}

/// The kind of device the recipient has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetKind {
    /// Desktop.
    Desktop,
    /// Android.
    Android,
    /// iOS.
    Ios,
}

/// What the sender knows about the recipient's device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recipient {
    /// The kind of receiving device.
    pub kind: TargetKind,
    /// Whether the recipient is a person, not an own device.
    pub person: bool,
    /// Whether notifications can be shown in the background (feature 19).
    pub background: bool,
    /// Whether the receiver accepts wake tokens (capability card key 6 not 0).
    pub wake: bool,
    /// Bytes the notification service extension may download.
    pub nse_budget: u64,
    /// The recipient's display name.
    pub name: String,
}

/// Whether the recipient is connected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Presence {
    /// Connected now.
    Online,
    /// A phone that is not connected but can be woken with a notification.
    Asleep,
    /// Not connected.
    Offline,
    /// Unknown; treated as the slowest case.
    Unknown,
}

/// A guardian device that can hold a send.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuardianState {
    /// The guardian's display name.
    pub name: String,
    /// Whether the guardian is connected.
    pub online: bool,
    /// How many bytes the guardian is willing to hold.
    pub max_bytes: u64,
    /// How long the guardian is willing to hold, in seconds.
    pub max_hold: u64,
    /// Whether the guardian is a device of the receiver.
    pub receivers: bool,
}

/// What the relay offers now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayCaps {
    /// Whether the server mailbox is enabled.
    pub mailbox: bool,
    /// Largest send the mailbox accepts, in bytes.
    pub mailbox_max: u64,
    /// Quota left today, when the relay reports it.
    pub quota_left: Option<u64>,
    /// When the daily quota resets, in seconds since the Unix epoch.
    pub quota_resets: u64,
}

/// Everything `plan()` needs to know; a snapshot, not observed by the function.
#[allow(clippy::struct_excessive_bools)] // the card's input shape: independent yes/no facts
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanInput {
    /// The sender and the current time.
    pub sender: SenderContext,
    /// The recipient's device.
    pub recipient: Recipient,
    /// Whether the recipient is connected.
    pub presence: Presence,
    /// Expiry of the sender's wake token, if it holds one.
    pub wake_token_expires: Option<u64>,
    /// Guardian devices that could hold the send.
    pub guardians: Vec<GuardianState>,
    /// What the relay offers.
    pub relay: RelayCaps,
    /// When the prekey used was created, in seconds since the Unix epoch.
    pub prekey_created: u64,
    /// Size of the send, in bytes.
    pub total_bytes: u64,
    /// Whether this is the first send to this person.
    pub first_time_with_person: bool,
    /// Whether the send goes directly, not through the relay; `None` while it is not known.
    pub direct_likely: Option<bool>,
    /// Whether the sender revoked the relationship.
    pub revoked: bool,
    /// Whether the recipient's app can receive this kind of send.
    pub kind_supported: bool,
}

/// How the send reaches the recipient.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Route {
    /// Directly over the live connection.
    Live,
    /// Through the named guardian device.
    Guardian(String),
    /// Waits in the sender's queue.
    SenderQueue,
    /// Through the server mailbox.
    ServerMailbox,
    /// Two notifications: one to the recipient and one to the sender.
    TwoTaps,
    /// Small enough for the iOS notification service extension.
    NseSmall,
}

/// When the send is expected to arrive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Arrival {
    /// Now.
    Now,
    /// In a few seconds.
    InSeconds,
    /// When someone taps the notification.
    WhenTapped,
    /// When someone opens the app.
    WhenOpensApp,
    /// When the device turns on.
    WhenDeviceOn,
    /// When both sides tap.
    TwoTaps,
    /// When both sides are open.
    NeedsBothOpen,
    /// It goes now, and may meet the relay's daily quota on its way: nothing is said of it.
    Unknown,
}

/// What the sender's device has to do to keep the send going.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Duty {
    /// Nothing.
    Nothing,
    /// Keep this device on and connected.
    KeepThisDeviceOn,
    /// Tap when notified.
    TapWhenNotified,
    /// Keep the app open.
    KeepAppOpen,
}

/// Why the send cannot go ahead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// The relationship was revoked.
    Revoked,
    /// The recipient has to update the app.
    UpdateNeeded,
    /// The send is too big.
    TooBig,
    /// The relay's daily quota is used up; it resets at the given time.
    QuotaToday(u64),
}

/// What the sender is promised before touching.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// How the send will reach the recipient.
    pub route: Route,
    /// When it is expected to arrive.
    pub arrival: Arrival,
    /// What the sender's device must do.
    pub duty: Duty,
    /// When the send expires, in seconds since the Unix epoch.
    pub deadline: Option<u64>,
    /// Whether the recipient has to accept first.
    pub needs_accept: bool,
    /// Why the send is blocked, if it is.
    pub blocked: Option<Block>,
}

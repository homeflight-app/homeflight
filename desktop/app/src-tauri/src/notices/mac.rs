//! A notice on macOS. Not by the plugin: it throws the click away, or holds a thread and a timer for each
//! notice until the user touches it. Here one delegate hears the clicks of all of them.
//!
//! `NSUserNotification` is deprecated, and it is what the plugin's own crate uses: the system asks for the
//! permission by itself, where the framework that follows it would have us ask.
#![allow(deprecated)]
// A class that macOS calls can only be made with `unsafe`. It is allowed in this file alone.
#![allow(unsafe_code)]

use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_foundation::{
    NSBundle, NSProcessInfo, NSString, NSUserNotification, NSUserNotificationCenter,
    NSUserNotificationCenterDelegate,
};
use tauri::AppHandle;

use super::{Notice, system};

/// Our sound for an arrival, by the name macOS knows it: the file in the bundle.
const ARRIVAL: &str = "arrival.wav";

/// How the identifier of a first send's notice starts. It stays with the notice when the app ends.
const ASK: &str = "ask:";
const OPEN: &str = "open:";

/// What a click does, with whether it asks again about the first sends.
type Click = Box<dyn Fn(bool)>;

define_class!(
    // SAFETY: `NSObject` asks nothing of its subclasses, and this one has no `Drop`.
    #[unsafe(super(NSObject))]
    #[ivars = Click]
    struct Listener;

    // SAFETY: it asks nothing more of a subclass of `NSObject`.
    unsafe impl NSObjectProtocol for Listener {}

    // SAFETY: all its methods are optional, and these two have the types it declares.
    unsafe impl NSUserNotificationCenterDelegate for Listener {
        #[unsafe(method(userNotificationCenter:didActivateNotification:))]
        fn did_activate(&self, center: &NSUserNotificationCenter, clicked: &NSUserNotification) {
            self.heard(clicked);
            center.removeDeliveredNotification(clicked);
        }

        /// Also with our window in front.
        #[unsafe(method(userNotificationCenter:shouldPresentNotification:))]
        fn should_present(&self, _: &NSUserNotificationCenter, _: &NSUserNotification) -> bool {
            true
        }
    }
);

impl Listener {
    fn new(click: Click) -> Retained<Self> {
        let this = Self::alloc().set_ivars(click);
        // SAFETY: `init` of `NSObject` takes nothing and returns the object.
        unsafe { msg_send![super(this), init] }
    }

    fn heard(&self, clicked: &NSUserNotification) {
        let id = clicked.identifier().map(|id| id.to_string());
        (self.ivars())(asks(id.as_deref()));
    }
}

/// Whether the notice `id` is of a first send. One of an older version, or with none, only opens Home.
fn asks(id: Option<&str>) -> bool {
    id.is_some_and(|id| id.starts_with(ASK))
}

/// `notice` as macOS takes it. The system plays the sound, so its Do Not Disturb wins.
fn made(notice: &Notice) -> Retained<NSUserNotification> {
    let kind = if notice.first_send { ASK } else { OPEN };
    // One that repeats would take the place of the notice before.
    let unique = NSProcessInfo::processInfo().globallyUniqueString();
    let made = NSUserNotification::new();
    made.setIdentifier(Some(&NSString::from_str(&format!("{kind}{unique}"))));
    made.setTitle(Some(&NSString::from_str(&notice.title)));
    made.setInformativeText(Some(&NSString::from_str(&notice.body)));
    made.setHasActionButton(false);
    if notice.sounds() {
        made.setSoundName(Some(&NSString::from_str(ARRIVAL)));
    }
    made
}

/// The system's center. A program outside a bundle has none, and asking for it would panic.
fn center() -> Option<Retained<NSUserNotificationCenter>> {
    let bundled = NSBundle::mainBundle().bundleIdentifier().is_some();
    bundled.then(NSUserNotificationCenter::defaultUserNotificationCenter)
}

/// Hears the clicks from now on. To be called once, on the main thread, before the app has finished
/// launching: the click that starts it is told right after.
pub(crate) fn listen(app: &AppHandle) {
    let Some(center) = center() else {
        return;
    };
    let app = app.clone();
    let listener = Listener::new(Box::new(move |ask| system::clicked(&app, ask)));
    // SAFETY: the center does not retain it, and it is never freed: see below.
    unsafe { center.setDelegate(Some(ProtocolObject::from_ref(&*listener))) };
    // The only one, until the process ends.
    std::mem::forget(listener);
}

/// Shows it, on the main thread, where its click is heard. Nothing waits for it.
pub(super) fn show(app: &AppHandle, notice: &Notice) {
    let notice = notice.clone();
    // What it says is on Home too, whether the system shows it or not.
    let _ = app.run_on_main_thread(move || {
        // An app without a window may get no event for hours, and AppKit empties its own pool at each.
        autoreleasepool(|_| {
            if let Some(center) = center() {
                center.deliverNotification(&made(&notice));
            }
        });
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use std::sync::mpsc;

    use super::super::About;
    use super::*;

    fn notice(about: About) -> Notice {
        Notice::new(about, "Ana".to_owned(), "a.txt".to_owned())
    }

    fn text(of: Option<Retained<NSString>>) -> Option<String> {
        of.map(|text| text.to_string())
    }

    #[test]
    fn a_click_asks_only_when_its_notice_is_of_a_first_send() {
        let (clicks, clicked) = mpsc::channel();
        let listener = Listener::new(Box::new(move |ask| clicks.send(ask).unwrap()));
        let mut opened = notice(About::Ask);
        opened.first_send = false;
        for (notice, ask) in [
            (notice(About::Ask), true),
            (notice(About::Arrival), false),
            (notice(About::Failure), false),
            (notice(About::Other), false),
            (opened, false),
        ] {
            listener.heard(&made(&notice));
            assert_eq!(clicked.try_recv(), Ok(ask), "{notice:?}");
        }
    }

    #[test]
    fn a_notice_that_does_not_say_what_it_is_opens_home() {
        let (clicks, clicked) = mpsc::channel();
        let listener = Listener::new(Box::new(move |ask| clicks.send(ask).unwrap()));
        let unknown = NSUserNotification::new();
        listener.heard(&unknown);
        assert_eq!(clicked.try_recv(), Ok(false));
        // As the versions with the plugin named them.
        let old = "8E2B5C0A-6E0B-4C57-9D53-0B9D0B5C1A11";
        unknown.setIdentifier(Some(&NSString::from_str(old)));
        listener.heard(&unknown);
        assert_eq!(clicked.try_recv(), Ok(false));
    }

    #[test]
    fn it_carries_its_words_its_sound_and_a_name_of_its_own() {
        let ask = made(&notice(About::Ask));
        assert_eq!(text(ask.title()).as_deref(), Some("Ana"));
        assert_eq!(text(ask.informativeText()).as_deref(), Some("a.txt"));
        assert_eq!(text(ask.soundName()).as_deref(), Some("arrival.wav"));
        assert!(!ask.hasActionButton());
        assert!(text(made(&notice(About::Other)).soundName()).is_none());
        let again = made(&notice(About::Ask));
        assert_ne!(text(ask.identifier()), text(again.identifier()));
    }
}

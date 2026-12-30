//! Table tests and proptest of `decide`: one row per rule.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::time::Duration;

use hf_delivery::{
    Act, Action, CODE_CLEAR_AFTER, Content, FileKind, Input, Origin, Surface, TRUST_AGE, decide,
};
use hf_note::check_link;
use hf_proto::common::Ext;
use hf_proto::control::ReceivePrefs;
use proptest::prelude::*;

const OLD: Duration = Duration::from_hours(25);
const NEW: Duration = Duration::from_hours(1);

fn own(age: Duration, recognised: bool) -> Origin {
    Origin::OwnDevice { age, recognised }
}

fn all_on() -> ReceivePrefs {
    ReceivePrefs {
        open_links: true,
        copy_texts: true,
        open_files: true,
        issued: 0,
        ext: Ext::default(),
    }
}

fn base(content: Content) -> Input {
    Input {
        origin: own(OLD, false),
        prefs: all_on(),
        content,
        actions_last_minute: 0,
        locked: false,
        clipboard_without_focus: true,
        surface: Surface::Desktop,
    }
}

fn link(url: &str) -> Content {
    Content::Link(check_link(url))
}

#[test]
fn https_link_that_may_open_alone_does_it() {
    let action = decide(&base(link("https://bank.example/")));
    assert_eq!(action, Action::Auto(Act::OpenLink));
}

#[test]
fn http_and_unusual_https_links_are_buttons() {
    for url in [
        "http://bank.example/",
        "https://user@bank.example/",
        "https://1.2.3.4/",
        "https://bank.example:8443/",
    ] {
        let action = decide(&base(link(url)));
        assert_eq!(action, Action::Button(Act::OpenLink), "{url}");
    }
}

#[test]
fn other_schemes_are_only_shown() {
    for url in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,hi",
        "intent:x",
    ] {
        assert_eq!(decide(&base(link(url))), Action::Show, "{url}");
    }
}

#[test]
fn a_person_never_gives_auto() {
    for content in [
        link("https://bank.example/"),
        Content::Text("hello".into()),
        Content::File(FileKind::Image),
    ] {
        let mut input = base(content);
        input.origin = Origin::Person;
        assert!(
            !matches!(decide(&input), Action::Auto(_)),
            "{:?}",
            decide(&input)
        );
        assert!(matches!(decide(&input), Action::Button(_)));
    }
}

#[test]
fn a_new_device_is_not_trusted_until_recognised_or_a_day_old() {
    let mut input = base(link("https://bank.example/"));
    input.origin = own(NEW, false);
    assert_eq!(decide(&input), Action::Button(Act::OpenLink));

    input.origin = own(NEW, true);
    assert_eq!(decide(&input), Action::Auto(Act::OpenLink));

    input.origin = own(TRUST_AGE, false);
    assert_eq!(decide(&input), Action::Auto(Act::OpenLink));
}

#[test]
fn the_fourth_action_in_a_minute_is_a_button() {
    let mut input = base(link("https://bank.example/"));
    input.actions_last_minute = 2;
    assert_eq!(decide(&input), Action::Auto(Act::OpenLink));

    input.actions_last_minute = 3;
    assert_eq!(decide(&input), Action::Button(Act::OpenLink));
}

#[test]
fn a_locked_session_is_only_a_button() {
    let mut input = base(link("https://bank.example/"));
    input.locked = true;
    assert_eq!(decide(&input), Action::Button(Act::OpenLink));

    let mut text = base(Content::Text("hello".into()));
    text.locked = true;
    assert_eq!(decide(&text), Action::Button(Act::Copy));
}

#[test]
fn a_mobile_app_not_in_front_is_only_a_button() {
    let mut input = base(link("https://bank.example/"));
    input.surface = Surface::Mobile { in_front: false };
    assert_eq!(decide(&input), Action::Button(Act::OpenLink));

    input.surface = Surface::Mobile { in_front: true };
    assert_eq!(decide(&input), Action::Auto(Act::OpenLink));
}

#[test]
fn each_switch_off_prevents_auto_but_keeps_the_button() {
    let mut link_input = base(link("https://bank.example/"));
    link_input.prefs.open_links = false;
    assert_eq!(decide(&link_input), Action::Button(Act::OpenLink));

    let mut text = base(Content::Text("hello".into()));
    text.prefs.copy_texts = false;
    assert_eq!(decide(&text), Action::Button(Act::Copy));

    let mut image = base(Content::File(FileKind::Image));
    image.prefs.open_files = false;
    image.prefs.copy_texts = false;
    assert_eq!(decide(&image), Action::Button(Act::OpenFile));
}

#[test]
fn text_is_copied_and_never_opens_a_link() {
    for (text, act) in [
        ("hello", Act::Copy),
        ("look https://bank.example/", Act::Copy),
        ("123", Act::Copy),
        ("1234", Act::CopyCode),
        ("12345678", Act::CopyCode),
        ("123456789", Act::Copy),
        ("12a45", Act::Copy),
    ] {
        assert_eq!(
            decide(&base(Content::Text(text.into()))),
            Action::Auto(act),
            "{text}"
        );
    }
    assert_eq!(CODE_CLEAR_AFTER, Duration::from_mins(1));
}

#[test]
fn text_is_a_button_when_the_clipboard_needs_focus() {
    let mut input = base(Content::Text("hello".into()));
    input.clipboard_without_focus = false;
    assert_eq!(decide(&input), Action::Button(Act::Copy));
}

#[test]
fn images_open_or_copy_on_desktop() {
    let mut input = base(Content::File(FileKind::Image));
    assert_eq!(decide(&input), Action::Auto(Act::OpenFile));

    input.prefs.open_files = false;
    input.prefs.copy_texts = true;
    assert_eq!(decide(&input), Action::Auto(Act::Copy));

    input.clipboard_without_focus = false;
    assert_eq!(decide(&input), Action::Button(Act::Copy));

    input.surface = Surface::Mobile { in_front: true };
    assert_eq!(decide(&input), Action::Button(Act::OpenFile));
}

#[test]
fn a_phone_never_opens_an_image_by_itself() {
    let mut input = base(Content::File(FileKind::Image));
    input.origin = own(OLD, false);
    input.surface = Surface::Mobile { in_front: true };
    assert_eq!(decide(&input), Action::Button(Act::OpenFile));
}

#[test]
fn video_audio_pdf_calendar_and_contact_are_always_buttons() {
    for kind in [
        FileKind::Video,
        FileKind::Audio,
        FileKind::Pdf,
        FileKind::Calendar,
        FileKind::Contact,
    ] {
        let input = base(Content::File(kind));
        assert_eq!(decide(&input), Action::Button(Act::OpenFile), "{kind:?}");
    }
}

#[test]
fn dangerous_and_other_files_are_only_shown() {
    for kind in [FileKind::Dangerous, FileKind::Other] {
        assert_eq!(decide(&base(Content::File(kind))), Action::Show, "{kind:?}");
    }
}

fn arbitrary_content() -> impl Strategy<Value = Content> {
    prop_oneof![
        any::<String>().prop_map(|s| Content::Link(check_link(&s))),
        "[a-zA-Z0-9 ]{0,12}".prop_map(Content::Text),
        prop_oneof![
            Just(FileKind::Image),
            Just(FileKind::Video),
            Just(FileKind::Audio),
            Just(FileKind::Pdf),
            Just(FileKind::Calendar),
            Just(FileKind::Contact),
            Just(FileKind::Dangerous),
            Just(FileKind::Other),
        ]
        .prop_map(Content::File),
    ]
}

fn arbitrary_origin() -> impl Strategy<Value = Origin> {
    prop_oneof![
        Just(Origin::Person),
        (0u64..86_400u64, any::<bool>())
            .prop_map(|(secs, recognised)| own(Duration::from_secs(secs), recognised)),
    ]
}

fn arbitrary_input() -> impl Strategy<Value = Input> {
    (
        arbitrary_origin(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
        arbitrary_content(),
        any::<u8>(),
        any::<bool>(),
        any::<bool>(),
        any::<bool>(),
    )
        .prop_map(
            |(
                origin,
                open_links,
                copy_texts,
                open_files,
                in_front,
                content,
                count,
                locked,
                clipboard,
                mobile,
            )| Input {
                origin,
                prefs: ReceivePrefs {
                    open_links,
                    copy_texts,
                    open_files,
                    issued: 0,
                    ext: Ext::default(),
                },
                content,
                actions_last_minute: count,
                locked,
                clipboard_without_focus: clipboard,
                surface: if mobile {
                    Surface::Mobile { in_front }
                } else {
                    Surface::Desktop
                },
            },
        )
}

proptest! {
    #[test]
    fn person_locked_or_dangerous_never_gives_auto(input in arbitrary_input()) {
        let action = decide(&input);
        if matches!(input.origin, Origin::Person) || input.locked {
            prop_assert!(!matches!(action, Action::Auto(_)));
        }
        if matches!(input.content, Content::File(FileKind::Dangerous)) {
            prop_assert!(!matches!(action, Action::Auto(_)));
            prop_assert!(!matches!(action, Action::Button(_)));
        }
        if matches!(input.surface, Surface::Mobile { .. })
            && matches!(input.content, Content::File(FileKind::Image))
        {
            prop_assert!(!matches!(action, Action::Auto(_)));
        }
    }
}

//! The address a notice on Windows carries: what it can do, and what the toast holds.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use homeflight_lib::notices::link::{command, opened, xml};
use homeflight_lib::notices::{About, Notice};

fn made(about: About, title: &str, body: &str) -> String {
    let notice = Notice::new(about, title.to_owned(), body.to_owned());
    xml(&notice, notice.first_send)
}

fn args(rest: &[&str]) -> Vec<String> {
    let all = ["homeflight.exe"].iter().chain(rest);
    all.map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn only_the_fixed_words_say_anything() {
    assert_eq!(opened(&args(&["homeflight-notice:open"])), Some(false));
    assert_eq!(opened(&args(&["homeflight-notice:ask"])), Some(true));
}

#[test]
fn anything_else_of_that_address_only_opens_the_window() {
    let long = format!("homeflight-notice:{}", "a".repeat(10_000));
    for other in [
        "homeflight-notice:",
        "homeflight-notice:send",
        "homeflight-notice:C:\\Users\\me\\secret.txt",
        "homeflight-notice://https://homeflight.app/i#invitation",
        "homeflight-notice:%61%73%6b",
        "homeflight-notice:ask%20--to%20aa",
        "homeflight-notice:ask ",
        "HOMEFLIGHT-NOTICE:ASK",
        &long,
    ] {
        assert_eq!(opened(&args(&[other])), Some(false), "{other}");
    }
}

#[test]
fn nothing_else_is_read_of_a_start_by_that_address() {
    for all in [
        &["homeflight-notice:ask", "send"][..],
        &["send", "--to", "aa", "homeflight-notice:open"][..],
        &["homeflight-notice:ask", "--hidden"][..],
    ] {
        assert_eq!(opened(&args(all)), Some(false), "{all:?}");
    }
    assert_eq!(opened(&args(&["send", "a.txt"])), None);
    assert_eq!(opened(&args(&["homeflight-noticé"])), None);
    assert_eq!(opened(&args(&[])), None);
}

#[test]
fn the_program_and_the_address_are_quoted() {
    let exe = Path::new(r"C:\Users\A B\Homeflight\homeflight.exe");
    let wanted = r#""C:\Users\A B\Homeflight\homeflight.exe" "%1""#;
    assert_eq!(command(exe), wanted);
}

#[test]
fn names_stay_text_in_the_toast() {
    let title = "</text><audio src=\"x\"/> & \u{1} co";
    let made = made(About::Arrival, title, "a<b");
    assert!(made.contains("&lt;/text&gt;&lt;audio src=\"x\"/&gt; &amp;  co</text>"));
    assert!(made.contains(">a&lt;b</text>"));
    assert!(!made.contains("<audio"), "{made}");
    assert!(made.contains("activationType=\"protocol\" launch=\"homeflight-notice:open\""));
}

#[test]
fn a_first_send_asks_and_what_nobody_waits_for_is_silent() {
    let ask = made(About::Ask, "a", "");
    assert!(ask.contains("launch=\"homeflight-notice:ask\""));
    assert!(made(About::Other, "a", "").contains("<audio silent=\"true\"/>"));
}

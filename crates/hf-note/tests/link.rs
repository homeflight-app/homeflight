//! Table tests of `check_link`: one row per rule.

#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use hf_note::{Scheme, Warning, check_link};

#[test]
fn https_opens_alone() {
    let link = check_link("https://bank.example/account?x=1");
    assert_eq!(link.scheme, Scheme::Https);
    assert_eq!(link.url, "https://bank.example/account?x=1");
    assert_eq!(link.display_host, "bank.example");
    assert_eq!(link.registrable_domain.as_deref(), Some("bank.example"));
    assert!(link.warnings.is_empty());
    assert!(link.may_auto_open);
}

#[test]
fn the_registrable_domain_is_the_one_in_bold() {
    assert_eq!(
        check_link("https://www.bank.example/")
            .registrable_domain
            .as_deref(),
        Some("bank.example")
    );
    assert_eq!(
        check_link("https://a.b.bank.co.uk/")
            .registrable_domain
            .as_deref(),
        Some("bank.co.uk")
    );
}

#[test]
fn http_never_opens_alone() {
    let link = check_link("http://bank.example/");
    assert_eq!(link.scheme, Scheme::Http);
    assert_eq!(link.warnings, vec![Warning::Insecure]);
    assert!(!link.may_auto_open);
    assert_eq!(Warning::Insecure.message(), "Not a secure address");
}

#[test]
fn a_user_in_the_url_is_rejected() {
    let link = check_link("https://user@host.example/");
    assert_eq!(link.display_host, "host.example");
    assert!(link.warnings.contains(&Warning::UnusualAddress));
    assert!(!link.may_auto_open);
}

#[test]
fn an_ip_host_never_opens_alone() {
    let link = check_link("https://1.2.3.4/");
    assert_eq!(link.display_host, "1.2.3.4");
    assert_eq!(link.registrable_domain, None);
    assert!(link.warnings.contains(&Warning::UnusualAddress));
    assert!(!link.may_auto_open);
    assert!(!check_link("https://[::1]/").may_auto_open);
}

#[test]
fn a_non_default_port_never_opens_alone() {
    let link = check_link("https://bank.example:8443/x");
    assert!(link.warnings.contains(&Warning::UnusualAddress));
    assert!(!link.may_auto_open);
    assert!(check_link("https://bank.example:443/x").may_auto_open);
}

#[test]
fn an_idn_is_shown_as_punycode_with_a_warning() {
    // `bаnk.example`, with the Cyrillic `а` (U+0430) in place of the Latin one.
    let link = check_link("https://b\u{430}nk.example/");
    assert_eq!(link.display_host, "xn--bnk-6cd.example");
    assert!(link.warnings.contains(&Warning::UnusualAddress));
    assert!(!link.may_auto_open);
    // A host written all in Cyrillic is confusable even though it is one script.
    assert!(!check_link("https://\u{435}\u{445}ample.\u{441}\u{43e}\u{43c}/").may_auto_open);
}

#[test]
fn a_plain_idn_still_opens_alone() {
    let link = check_link("https://m\u{fc}nchen.de/");
    assert_eq!(link.display_host, "xn--mnchen-3ya.de");
    assert!(link.warnings.contains(&Warning::UnusualAddress));
    assert!(link.may_auto_open);
}

#[test]
fn a_long_url_never_opens_alone() {
    let long = |len: usize| {
        let mut url = String::from("https://bank.example/");
        url.push_str(&"a".repeat(len - url.len()));
        url
    };
    assert_eq!(long(2048).len(), 2048);
    assert_eq!(long(2049).len(), 2049);
    assert!(check_link(&long(2048)).may_auto_open);
    let link = check_link(&long(2049));
    assert!(link.warnings.contains(&Warning::TooLong));
    assert!(!link.may_auto_open);
    assert_eq!(link.url.len(), 2049);
}

#[test]
fn a_shortener_never_opens_alone() {
    let link = check_link("https://bit.ly/3xYz");
    assert_eq!(link.warnings, vec![Warning::Shortener]);
    assert!(!link.may_auto_open);
}

#[test]
fn shorteners_with_a_trailing_dot_or_a_subdomain_do_not_auto_open() {
    for host in ["bit.ly.", "www.bit.ly", "a.b.tinyurl.com"] {
        let link = check_link(&format!("https://{host}/x"));
        assert!(
            link.warnings.contains(&Warning::Shortener),
            "{host}: {:?}",
            link.warnings
        );
        assert!(!link.may_auto_open, "{host}");
    }
}

#[test]
fn anything_but_http_is_text() {
    for raw in [
        "javascript:alert(1)",
        "file:///etc/passwd",
        "data:text/html,hello",
        "smb://host/share",
        "not a link",
        "",
    ] {
        let link = check_link(raw);
        assert_eq!(link.scheme, Scheme::Other, "{raw}");
        assert!(!link.may_auto_open, "{raw}");
        assert!(link.warnings.is_empty(), "{raw}");
    }
    assert!(check_link("javascript:alert(1)").display_host.is_empty());
    assert!(check_link("not a link").url.is_empty());
}

#[test]
fn the_scheme_is_case_insensitive_and_the_host_folded() {
    let link = check_link("HTTPS://BANK.EXAMPLE/Account");
    assert_eq!(link.scheme, Scheme::Https);
    assert_eq!(link.display_host, "bank.example");
    assert!(link.may_auto_open);
}

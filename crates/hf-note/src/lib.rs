//! Links and text of notes, sanitized in one place. The only crate that parses a URL: no interface does it on its
//! own, and nothing is made clickable without passing through here.

use unicode_security::MixedScript;
use url::{Host, Url};

mod text;

pub use text::{clean_text, first_url, flags};

/// Longest URL that may be opened without a tap; longer ones are kept but need one.
const MAX_AUTO_OPEN: usize = 2048;

/// Hosts that hide their destination behind a redirect.
const SHORTENERS: &[&str] = &[
    "bit.ly",
    "buff.ly",
    "cutt.ly",
    "goo.gl",
    "is.gd",
    "ow.ly",
    "rb.gy",
    "rebrand.ly",
    "t.co",
    "t.ly",
    "tinyurl.com",
];

/// Scheme of a URL, from the point of view of opening it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scheme {
    /// HTTPS, the only one that may be opened without asking.
    Https,
    /// HTTP, opened only with a tap.
    Http,
    /// Anything else (`javascript:`, `file:`, `data:`, app schemes): text, never a link.
    Other,
}

/// Something the interface has to say next to the link before it is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    /// Plain HTTP.
    Insecure,
    /// A trick to hide where it goes: `usuario@`, a port, an IP, an IDN or control characters.
    UnusualAddress,
    /// A URL shortener.
    Shortener,
    /// Longer than [`MAX_AUTO_OPEN`].
    TooLong,
}

impl Warning {
    /// Text to show with the link.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::Insecure => "Not a secure address",
            Self::UnusualAddress => "Unusual address",
            Self::Shortener => "A shortened address: where it leads is not known",
            Self::TooLong => "Address too long",
        }
    }
}

/// A URL of a note, parsed, with what is needed to show it and to decide whether it may open alone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The URL as parsed and serialized, ready to hand to a browser. Empty if it could not be parsed.
    pub url: String,
    /// Scheme.
    pub scheme: Scheme,
    /// Host as it is shown: punycode for an IDN, the address for an IP. Empty if there is no host.
    pub display_host: String,
    /// Registrable domain of the host, shown in bold, if it has one.
    pub registrable_domain: Option<String>,
    /// What must be said before opening it.
    pub warnings: Vec<Warning>,
    /// Whether it may be opened without asking.
    pub may_auto_open: bool,
}

/// Parses a URL and says whether it may open alone, what to warn about and which domain to show in bold.
#[must_use]
pub fn check_link(raw: &str) -> Link {
    let Ok(url) = Url::parse(raw) else {
        return Link {
            url: String::new(),
            scheme: Scheme::Other,
            display_host: String::new(),
            registrable_domain: None,
            warnings: Vec::new(),
            may_auto_open: false,
        };
    };
    let scheme = match url.scheme() {
        "https" => Scheme::Https,
        "http" => Scheme::Http,
        _ => Scheme::Other,
    };
    let host = url.host_str().unwrap_or_default();
    let (unicode_host, _) = idna::domain_to_unicode(host);
    let idn = unicode_host != host;
    let ip = matches!(url.host(), Some(Host::Ipv4(_) | Host::Ipv6(_)));
    let hidden = trick_host(&url, raw);
    let mut warnings = Vec::new();
    if scheme == Scheme::Http {
        warnings.push(Warning::Insecure);
    }
    if idn || hidden {
        warnings.push(Warning::UnusualAddress);
    }
    let mut automatic = scheme == Scheme::Https && !hidden && !confusable(&unicode_host);
    if psl::domain_str(host.trim_end_matches('.')).is_some_and(|d| SHORTENERS.contains(&d)) {
        warnings.push(Warning::Shortener);
        automatic = false;
    }
    if url.as_str().len() > MAX_AUTO_OPEN {
        warnings.push(Warning::TooLong);
        automatic = false;
    }
    Link {
        url: url.as_str().to_owned(),
        scheme,
        display_host: host.to_owned(),
        registrable_domain: if ip {
            None
        } else {
            psl::domain_str(host).map(ToOwned::to_owned)
        },
        warnings,
        may_auto_open: automatic,
    }
}

/// Whether the URL carries one of the usual tricks to hide where it goes: `usuario@`, a port, an IP
/// or control characters in the text it came from.
fn trick_host(url: &Url, raw: &str) -> bool {
    !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || matches!(url.host(), Some(Host::Ipv4(_) | Host::Ipv6(_)))
        || raw.chars().any(char::is_control)
}

/// Whether a host mixes alphabets or is written with letters of another alphabet that look like ours
/// (`ехample.сом` in Cyrillic).
fn confusable(unicode_host: &str) -> bool {
    if unicode_host.is_ascii() {
        return false;
    }
    !unicode_host.is_single_script()
        || unicode_host.chars().any(|c| {
            !c.is_ascii() && unicode_security::is_potential_mixed_script_confusable_char(c)
        })
}

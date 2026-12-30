//! Error codes of wire.md §12.

use core::fmt;

macro_rules! errors {
    ($($variant:ident = $code:literal, $name:literal, $doc:literal;)*) => {
        /// One error code of wire.md §12. Errors carry nothing beyond the code.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum Error {
            $(#[doc = $doc] $variant,)*
            /// A code not defined in version 1, kept as received (§2.2 rule 4, §12).
            Unknown(u64),
        }

        impl Error {
            /// The numeric code sent on the wire.
            #[must_use]
            pub fn code(self) -> u64 {
                match self { $(Error::$variant => $code,)* Error::Unknown(code) => code }
            }

            /// The name of the code in wire.md §12, for example `bad-request`, or `other reason` for
            /// an unknown code.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self { $(Error::$variant => $name,)* Error::Unknown(_) => "other reason" }
            }

            /// The error with this wire code, if it is defined.
            #[must_use]
            pub fn from_code(code: u64) -> Option<Error> {
                match code { $($code => Some(Error::$variant),)* _ => None }
            }
        }
    };
}

errors! {
    BadRequest = 1, "bad-request", "Malformed CBOR, wrong types, or a limit of §13 exceeded.";
    UnsupportedVersion = 2, "unsupported-version", "Suite, path version or ALPN not supported.";
    CriticalUnknown = 3, "critical-unknown", "A key in `crit` is unknown (§2.2).";
    AuthFailed = 4, "auth-failed", "Owner signature, live hello or MAC invalid.";
    NotFound = 5, "not-found", "Not found.";
    NotConnected = 6, "not-connected", "The receiver did not come within the wait.";
    RateLimited = 7, "rate-limited", "Per-IP, per-token or per-mailbox limit.";
    QuotaExceeded = 8, "quota-exceeded", "Daily quota spent.";
    TooLarge = 9, "too-large", "Declared length above the limit.";
    PowRequired = 10, "pow-required", "Live hello without registration for an unknown mailbox.";
    PowInvalid = 11, "pow-invalid", "Proof of work invalid or stale.";
    Reserved12 = 12, "reserved", "reserved";
    AttestationFailed = 13, "attestation-failed", "App Attest or Play Integrity check failed.";
    Unlicensed = 14, "unlicensed", "Play Integrity did not say `LICENSED`.";
    Expired = 15, "expired", "Wake token, invite, challenge or watch expired.";
    Replay = 16, "replay", "A single-use value was used twice.";
    NameplateUsed = 17, "nameplate-used", "The pairing channel is full or was used.";
    Reserved18 = 18, "reserved", "reserved";
    PeerGone = 19, "peer-gone", "The other side of a pipe went away.";
    PushFailed = 20, "push-failed", "`hf-push` or the push provider failed.";
    Rejected = 21, "rejected", "An envelope was refused (§4.6); the reason is not given.";
    Internal = 22, "internal", "Unexpected failure.";
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
mod tests {
    use super::Error;

    #[test]
    fn codes_round_trip() {
        for code in 1..=22 {
            let e = Error::from_code(code).map(Error::code);
            assert_eq!(e, Some(code));
        }
        assert_eq!(Error::from_code(0), None);
        assert_eq!(Error::from_code(23), None);
        assert_eq!(Error::Unknown(23).code(), 23);
        assert_eq!(Error::Unknown(23).name(), "other reason");
        assert_eq!(Error::CriticalUnknown.name(), "critical-unknown");
    }
}

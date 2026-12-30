//! The `ring` TLS provider, installed once per test process as the binary does: `reqwest` is built with
//! `rustls-no-provider`, so the first client built without it panics.
#![allow(dead_code)]

/// Installs the provider, or does nothing when it is already the default.
pub fn install() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // The deprecation is only about missing post-quantum key exchange, which the relay does not need.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

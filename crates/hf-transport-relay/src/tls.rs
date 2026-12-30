//! The TLS settings shared by the HTTP client and the live WebSocket: rustls with the `ring` provider.

use std::sync::Arc;

use rustls::pki_types::CertificateDer;
use rustls::{ClientConfig, RootCertStore};

use crate::error::ClientError;

/// Trusts the web roots, or only `pinned` (a DER certificate) when given.
pub(crate) fn client_config(pinned: Option<&[u8]>) -> Result<Arc<ClientConfig>, ClientError> {
    let mut roots = RootCertStore::empty();
    match pinned {
        Some(der) => roots
            .add(CertificateDer::from(der.to_vec()))
            .map_err(|_| ClientError::Insecure)?,
        None => roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned()),
    }
    // The deprecation is only about missing post-quantum key exchange, which the relay does not need.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .map_err(|_| ClientError::Insecure)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    Ok(Arc::new(config))
}

//! A local `iroh-relay` with a self-signed certificate, for tests.

use std::net::Ipv4Addr;

use iroh::RelayUrl;
use iroh_relay::server::{CertConfig, RelayConfig, RelayUrls, Server, ServerConfig, TlsConfig};
use rustls::pki_types::CertificateDer;

#[allow(clippy::unwrap_used, clippy::expect_used)]
pub async fn run() -> (RelayUrl, CertificateDer<'static>, Server) {
    let cert =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::from(rustls::pki_types::PrivatePkcs8KeyDer::from(
        cert.signing_key.serialize_der(),
    ));
    let der = cert.cert.der().clone();
    let tls_config =
        rustls::ServerConfig::builder_with_provider(iroh_relay::tls::default_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![cert.cert.der().clone()], key)
            .unwrap();
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let tls = TlsConfig::from_https_listener(
        listener,
        CertConfig::Manual {
            server_config: tls_config,
        },
    )
    .unwrap();
    let url: RelayUrl = format!("https://{}", tls.https_bind_addr).parse().unwrap();
    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.tls = Some(tls);
    relay.key_cache_capacity = Some(1024);
    relay.relay_urls = Some(RelayUrls::new([url.clone()]).unwrap());
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    (url, der, Server::spawn(config).await.unwrap())
}

//! Two homes that cannot hear each other on the local network: a file goes through our own `iroh-relay`, and
//! the path is `relay` or `direct`, never a failure.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

use common::{dirs, ok_json, start, start_relay};
use iroh::RelayUrl;
use iroh_relay::server::{CertConfig, RelayConfig, RelayUrls, Server, ServerConfig, TlsConfig};
use rustls::pki_types::CertificateDer;

/// An `iroh-relay` on `127.0.0.1` with a self-signed certificate, its URL, and that certificate as a DER file.
async fn start_iroh_relay(dir: &Path) -> (RelayUrl, PathBuf, Server) {
    let cert =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()]).unwrap();
    let key = rustls::pki_types::PrivateKeyDer::from(rustls::pki_types::PrivatePkcs8KeyDer::from(
        cert.signing_key.serialize_der(),
    ));
    let der: CertificateDer<'static> = cert.cert.der().clone();
    let tls = rustls::ServerConfig::builder_with_provider(iroh_relay::tls::default_provider())
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)
        .unwrap();
    let listener = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let tls = TlsConfig::from_https_listener(listener, CertConfig::Manual { server_config: tls })
        .unwrap();
    let url: RelayUrl = format!("https://{}", tls.https_bind_addr).parse().unwrap();
    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.tls = Some(tls);
    relay.key_cache_capacity = Some(1024);
    relay.relay_urls = Some(RelayUrls::new([url.clone()]).unwrap());
    let mut config = ServerConfig::default();
    config.relay = Some(relay);
    let server = Server::spawn(config).await.unwrap();
    let file = dir.join("iroh-relay.der");
    std::fs::write(&file, der.as_ref()).unwrap();
    (url, file, server)
}

/// A self-signed DER certificate different from the iroh relay's, for the mailbox relay's `--pin-cert`.
fn other_cert(dir: &Path, name: &str) -> PathBuf {
    let cert = rcgen::generate_simple_self_signed(vec!["other.example".into()]).unwrap();
    let der: CertificateDer<'static> = cert.cert.der().clone();
    let file = dir.join(name);
    std::fs::write(&file, der.as_ref()).unwrap();
    file
}

/// A home with an identity, the mailbox relay and our iroh relay. `mailbox_pin`, when given, pins the
/// mailbox relay's certificate; `iroh_pin` pins the iroh relay's with `--iroh-pin-cert`.
async fn home(
    dir: &Path,
    name: &str,
    relay: &str,
    iroh: &RelayUrl,
    mailbox_pin: Option<&Path>,
    iroh_pin: &Path,
) -> PathBuf {
    let home = dir.join(name);
    let iroh = iroh.to_string();
    ok_json(&home, &["init", "--name", name]).await;
    let mut args: Vec<String> = vec![
        "relay".into(),
        "set".into(),
        relay.into(),
        "--dev".into(),
        "--iroh-relay".into(),
        iroh,
        "--iroh-pin-cert".into(),
        iroh_pin.to_str().unwrap().into(),
    ];
    if let Some(pin) = mailbox_pin {
        args.push("--pin-cert".into());
        args.push(pin.to_str().unwrap().into());
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    ok_json(&home, &refs).await;
    home
}

/// Pairs `a` with `b` by link, with `--yes` answering the confirmation.
async fn pair(a: &Path, b: &Path) {
    let (inviter, first) = start(a, &["pair", "invite"]).await;
    let link = first["link"].as_str().unwrap().to_owned();
    let joined = ok_json(b, &["pair", "join", &link]).await;
    assert_eq!(joined["paired"], "a");
    let (ok, done) = inviter.finish().await;
    assert!(ok, "the inviter failed: {done}");
}

/// A 5 MiB file of bytes that are not all the same, so a bad copy is not the same file.
fn pattern(size: usize) -> Vec<u8> {
    (0..size)
        .map(|i| u8::try_from((i * 7 + i / 251) & 0xff).unwrap_or(0))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_crosses_to_a_home_only_our_relay_can_reach() {
    let mailbox = start_relay().await;
    let tmp = dirs();
    let (iroh, cert, _server) = start_iroh_relay(tmp.path()).await;
    let mailbox_cert = other_cert(tmp.path(), "mailbox.der");
    let a = home(tmp.path(), "a", &mailbox, &iroh, Some(&mailbox_cert), &cert).await;
    let b = home(tmp.path(), "b", &mailbox, &iroh, None, &cert).await;
    pair(&a, &b).await;

    let data = pattern(5 * 1024 * 1024);
    let file = tmp.path().join("photo.bin");
    std::fs::write(&file, &data).unwrap();
    let dir = tmp.path().join("received");

    let (receiver, first) = start(&b, &["receive", "--dir", dir.to_str().unwrap(), "--once"]).await;
    assert_eq!(first["receiving"], true, "{first}");

    let sent = ok_json(
        &a,
        &[
            "send",
            file.to_str().unwrap(),
            "--to",
            "b",
            "--via",
            "direct",
        ],
    )
    .await;
    let path = sent["path"].as_str().unwrap();
    assert!(
        path == "relay" || path == "direct",
        "the path was {path}: {sent}"
    );
    assert_eq!(sent["bytes"], 5 * 1024 * 1024);

    let (ok, done) = receiver.finish().await;
    assert!(ok, "the receiver failed: {done}");
    assert_eq!(std::fs::read(dir.join("photo.bin")).unwrap(), data);
    assert_eq!(done["received"], serde_json::json!(["photo.bin"]));
}

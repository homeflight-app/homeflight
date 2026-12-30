//! `https`/`wss` against an in-process relay behind a rustls acceptor, and the refusal of plain URLs.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::net::SocketAddr;
use std::sync::Arc;

use common::*;
use hf_proto::relay::QuotaTier;
use hf_transport_relay::{ClientError, Event, RelayClient, RelayConfig, token_hash};
use tokio::io::AsyncReadExt;
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};

const SIZE: u64 = 50 << 20;
/// The largest object: §6.1 allows a chunk object of 16 MiB plus its 16 KiB.
const OBJECT: u64 = 16 << 20;
const TOKEN: [u8; 16] = [9; 16];

/// A TLS terminator in front of `target`; returns its address and the certificate (DER) to pin.
async fn terminator(target: SocketAddr) -> (SocketAddr, Vec<u8>) {
    let cert = rcgen::generate_simple_self_signed(["127.0.0.1".to_owned()]).unwrap();
    let der = cert.cert.der().to_vec();
    let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der()));
    #[allow(deprecated)]
    let provider = Arc::new(tokio_rustls::rustls::crypto::ring::default_provider());
    let server = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key)
        .unwrap();
    let acceptor = TlsAcceptor::from(Arc::new(server));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                return;
            };
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let Ok(mut tls) = acceptor.accept(tcp).await else {
                    return;
                };
                let Ok(mut plain) = TcpStream::connect(target).await else {
                    return;
                };
                _ = tokio::io::copy_bidirectional(&mut tls, &mut plain).await;
            });
        }
    });
    (addr, der)
}

fn tls_config(addr: SocketAddr, der: &[u8]) -> RelayConfig {
    let mut c = config(addr);
    c.dev = false;
    c.url = format!("https://{addr}");
    c.pinned_cert = Some(der.to_vec());
    c
}

#[tokio::test]
async fn registers_goes_live_and_pipes_50_mib_over_tls() {
    let r = rig(|c| {
        c.dev = true;
        c.limits.pipe_wait_secs = 30;
    })
    .await;
    let (addr, der) = terminator(r.addr).await;
    let (receiver, mut rx) = RelayClient::connect(tls_config(addr, &der), keys(1))
        .await
        .unwrap();
    let Event::Connected(q) = wait_for(&mut rx, |e| matches!(e, Event::Connected(_))).await else {
        panic!()
    };
    assert_eq!(q.tier, QuotaTier::Free);
    receiver.register_tokens(&[token_hash(&TOKEN)], &[]);
    let (sender, _tx) = RelayClient::connect(tls_config(addr, &der), keys(2))
        .await
        .unwrap();
    for _ in 0..100 {
        if sender
            .presence(&mailbox_id(1), &TOKEN)
            .await
            .unwrap()
            .is_some()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    // Object n is one chunk: the total goes as several objects, each within the §6.1 maximum.
    let id = mailbox_id(1);
    let (mut left, mut n) = (SIZE, 0u64);
    while left > 0 {
        n += 1;
        let len = left.min(OBJECT);
        left -= len;
        let put = sender.send_object(&id, &T, n, &TOKEN, len, tokio::io::repeat(7).take(len));
        let get = async {
            let mut sink = tokio::io::sink();
            receiver.recv_object(&T, n, None, &mut sink).await.unwrap()
        };
        let (put, got) = tokio::join!(put, get);
        put.unwrap();
        assert_eq!(got.length, len);
    }
}

#[tokio::test]
async fn a_certificate_that_is_not_pinned_is_refused() {
    let r = rig(|_| {}).await;
    let (addr, _) = terminator(r.addr).await;
    let (_, other) = terminator(r.addr).await;
    let err = RelayClient::connect(tls_config(addr, &other), keys(1))
        .await
        .err()
        .unwrap();
    assert_eq!(err, ClientError::Transport);
}

#[tokio::test]
async fn plain_urls_need_dev() {
    let r = rig(|_| {}).await;
    let mut c = config(r.addr);
    c.dev = false;
    let err = RelayClient::connect(c, keys(1)).await.err().unwrap();
    assert_eq!(err, ClientError::Insecure);
    let mut c = config(r.addr);
    c.url = format!("ws://{}", r.addr);
    let err = RelayClient::connect(c, keys(1)).await.err().unwrap();
    assert_eq!(err, ClientError::Insecure);
    RelayClient::connect(config(r.addr), keys(1)).await.unwrap();
}

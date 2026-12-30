//! `trusted_proxies` takes networks: a peer inside one is the proxy and its `X-Forwarded-For` names the client.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::net::SocketAddr;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use common::{START, config};
use hf_relay::config::{Config, ProxyNet};
use hf_relay::routes;
use hf_relay::state::{Clock, State};
use tower::ServiceExt;

fn app(config: Config) -> Router {
    let (clock, _) = Clock::manual(START);
    routes::router(State::new(config, clock).unwrap())
}

async fn status(app: &Router, peer: &str, xff: &str) -> StatusCode {
    let mut req = Request::get("/v1/capabilities")
        .body(Body::empty())
        .unwrap();
    let addr = SocketAddr::new(peer.parse().unwrap(), 1234);
    req.extensions_mut().insert(ConnectInfo(addr));
    req.headers_mut()
        .insert("x-forwarded-for", xff.parse().unwrap());
    app.clone().oneshot(req).await.unwrap().status()
}

const PRODUCTION: &str = "origin = \"https://relay.test\"\npush_keys_hex = \"825853a20181a3010102783e6167653174377278796576327a33727738327374646c72726570796333396e766e38366c353037387a716b6635756173647938366a703673767079377061031af4865700021af4865700584000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000\"\n";

#[test]
fn a_network_and_a_single_address_parse_in_the_config() {
    for list in [
        "[\"10.89.0.0/24\"]",
        "[\"10.89.0.2\"]",
        "[\"2001:db8::/32\", \"::1\"]",
    ] {
        let text = format!("{PRODUCTION}trusted_proxies = {list}\n");
        assert!(Config::load(&text, []).is_ok(), "{list}");
    }
}

#[test]
fn a_bad_entry_fails_naming_the_entry() {
    for bad in [
        "10.89.0.0/33",
        "2001:db8::/129",
        "not-an-address",
        "10.0.0.1/x",
    ] {
        let text = format!("{PRODUCTION}trusted_proxies = [\"{bad}\"]\n");
        let err = Config::load(&text, []).unwrap_err();
        assert!(err.contains(bad), "{bad}: {err}");
    }
}

#[test]
fn a_single_address_is_a_full_length_prefix_and_a_network_matches_by_prefix() {
    let one: ProxyNet = "10.89.0.2".parse().unwrap();
    assert!(one.contains("10.89.0.2".parse().unwrap()));
    assert!(!one.contains("10.89.0.3".parse().unwrap()));
    let net: ProxyNet = "10.89.0.0/24".parse().unwrap();
    assert!(net.contains("10.89.0.7".parse().unwrap()));
    assert!(!net.contains("10.90.0.7".parse().unwrap()));
    let v6_one: ProxyNet = "2001:db8::1".parse().unwrap();
    assert!(v6_one.contains("2001:db8::1".parse().unwrap()));
    assert!(!v6_one.contains("2001:db8::2".parse().unwrap()));
    let v6_net: ProxyNet = "2001:db8::/32".parse().unwrap();
    assert!(v6_net.contains("2001:db8:1::5".parse().unwrap()));
    assert!(!v6_net.contains("2001:db9::1".parse().unwrap()));
}

#[tokio::test]
async fn a_peer_in_a_trusted_network_has_its_header_believed_as_the_client() {
    let mut c = config();
    c.limits.ip_per_second = 1;
    c.trusted_proxies = vec!["10.89.0.0/24".parse().unwrap()];
    let app = app(c);
    let mut limited = 0;
    for _ in 0..20 {
        limited += usize::from(
            status(&app, "10.89.0.7", "203.0.113.5").await == StatusCode::TOO_MANY_REQUESTS,
        );
    }
    assert!(limited >= 10, "203.0.113.5 is the client: {limited}");
    let client = status(&app, "10.89.0.7", "203.0.113.5").await;
    assert_eq!(client, StatusCode::TOO_MANY_REQUESTS, "the client's bucket");
    assert_eq!(
        status(&app, "10.89.0.7", "203.0.113.6").await,
        StatusCode::OK,
        "another client behind the same proxy"
    );
    assert_eq!(
        status(&app, "10.89.0.8", "203.0.113.5").await,
        StatusCode::TOO_MANY_REQUESTS,
        "same client from another address of the network"
    );
}

#[tokio::test]
async fn a_peer_outside_the_trusted_network_has_its_header_ignored() {
    let mut c = config();
    c.limits.ip_per_second = 1;
    c.trusted_proxies = vec!["10.89.0.0/24".parse().unwrap()];
    let app = app(c);
    for i in 0..20u16 {
        let xff = format!("203.0.113.{i}");
        _ = status(&app, "10.90.0.7", &xff).await;
    }
    assert_eq!(
        status(&app, "10.90.0.7", "198.51.100.9").await,
        StatusCode::TOO_MANY_REQUESTS,
        "the peer's own bucket is spent"
    );
    assert_eq!(
        status(&app, "10.90.0.8", "198.51.100.9").await,
        StatusCode::OK,
        "another peer"
    );
}

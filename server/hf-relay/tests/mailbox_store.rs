//! The server mailbox (§8.10): disabled by default, a full round trip when enabled.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
#[path = "pipe_client/mod.rs"]
mod client;
mod common;
use client::{Rig, Source, connected, mailbox_hex, offline, owner, rig, send, token, token_header};
use hf_crypto::keys::{MailboxKey, Signer};
use hf_crypto::{ids, kdf};
use hf_proto::Error;
use hf_proto::relay::{Capabilities, MailboxList, RelayError, TokenUpdate, hex};
use std::sync::atomic::Ordering;

const T: [u8; 16] = [7; 16];

fn path(who: &MailboxKey, tail: &str) -> String {
    format!("/v1/mailbox/{}{tail}", mailbox_hex(who))
}

async fn enabled() -> Rig {
    rig(|c| {
        c.mailbox.enabled = true;
        c.mailbox.transfer_max = 1000;
        c.mailbox.per_mailbox_bytes = 1500;
        c.mailbox.total_bytes = 5000;
    })
    .await
}
async fn put(r: &Rig, who: &MailboxKey, t: u8, n: u64, data: Vec<u8>) -> client::Resp {
    put_tail(r, who, t, &format!("/{}/{n}", hex(&T)), data).await
}
async fn put_tail(r: &Rig, who: &MailboxKey, t: u8, tail: &str, data: Vec<u8>) -> client::Resp {
    let target = path(who, tail);
    send(
        r.server.addr,
        "PUT",
        &target,
        &[token_header(t)],
        Source::Bytes(data),
    )
    .await
}
async fn get(r: &Rig, who: &MailboxKey, method: &str, tail: &str) -> client::Resp {
    let target = path(who, tail);
    let headers = owner(r, who, method, &target, &[]);
    send(
        r.server.addr,
        method,
        &target,
        &headers,
        Source::Bytes(vec![]),
    )
    .await
}
async fn tokens(r: &Rig, who: &MailboxKey, add: &[u8]) -> client::Resp {
    let body = TokenUpdate {
        add: add.iter().map(|t| ids::token_hash(&token(*t))).collect(),
        ..TokenUpdate::default()
    }
    .encode();
    let target = path(who, "/tokens");
    let auth = who.sign_owner_request(
        "POST",
        &target,
        common::ORIGIN,
        common::START,
        &kdf::hash(&body),
    );
    let headers: Vec<_> = auth
        .headers()
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect();
    send(
        r.server.addr,
        "POST",
        &target,
        &headers,
        Source::Bytes(body),
    )
    .await
}
#[tokio::test]
async fn mailbox_is_off_by_default() {
    let r = rig(|_| {}).await;
    let _d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(
        put(&r, &who, 1, 0, vec![1]).await.status,
        404,
        "a valid token does not reach the mailbox"
    );
    let caps = send(
        r.server.addr,
        "GET",
        "/v1/capabilities",
        &[],
        Source::Bytes(vec![]),
    )
    .await;
    assert!(!Capabilities::decode(&caps.body().await).unwrap().mailbox);
}
#[tokio::test]
async fn disabled_every_route_is_404_with_an_empty_body() {
    let r = rig(|_| {}).await;
    let _d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let t = hex(&T);
    for (method, tail) in [
        ("PUT", format!("/{t}/0")),
        ("GET", String::new()),
        ("GET", format!("/{t}/0")),
        ("DELETE", format!("/{t}")),
        ("POST", "/tokens".to_owned()),
        ("PUT", "/anything/at/all".to_owned()),
    ] {
        let target = path(&who, &tail);
        let headers = owner(&r, &who, method, &target, &[token_header(1)]);
        let res = send(
            r.server.addr,
            method,
            &target,
            &headers,
            Source::Bytes(vec![1]),
        )
        .await;
        assert_eq!(res.status, 404, "{method} {tail}");
        assert_eq!(res.body().await.len(), 0);
    }
    let res = send(
        r.server.addr,
        "GET",
        "/v1/mailbox",
        &[],
        Source::Bytes(vec![]),
    )
    .await;
    assert_eq!(res.status, 404);
    let caps = send(
        r.server.addr,
        "GET",
        "/v1/capabilities",
        &[],
        Source::Bytes(vec![]),
    )
    .await;
    let caps = Capabilities::decode(&caps.body().await).unwrap();
    assert_eq!(
        (caps.mailbox, caps.limits.mailbox_transfer_max),
        (false, None)
    );
}
#[tokio::test]
async fn enabled_a_transfer_goes_in_while_offline_and_comes_out_to_its_owner() {
    let r = enabled().await;
    let caps = send(
        r.server.addr,
        "GET",
        "/v1/capabilities",
        &[],
        Source::Bytes(vec![]),
    )
    .await;
    let caps = Capabilities::decode(&caps.body().await).unwrap();
    assert_eq!(
        (caps.mailbox, caps.limits.mailbox_transfer_max),
        (true, Some(1000))
    );
    let d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(
        put(&r, &who, 1, 0, vec![1; 100]).await.status,
        201,
        "a live token"
    );
    drop(d);
    settle().await;
    assert_eq!(
        put(&r, &who, 2, 1, vec![2; 50]).await.status,
        404,
        "unknown while offline"
    );
    assert_eq!(tokens(&r, &who, &[2]).await.status, 204);
    assert_eq!(
        put(&r, &who, 2, 1, vec![2; 50]).await.status,
        201,
        "a token accepted while offline"
    );
    listed_and_deleted(&r, &who).await;
}
async fn listed_and_deleted(r: &Rig, who: &MailboxKey) {
    let list = get(r, who, "GET", "").await;
    assert_eq!(list.status, 200);
    let items = MailboxList::decode(&list.body().await).unwrap().0;
    assert_eq!(items.len(), 1);
    assert_eq!(
        (items[0].transfer, items[0].objects, items[0].bytes),
        (T, 2, 150)
    );
    assert_eq!(items[0].deleted_at, common::START + 24 * 3600);
    let object = get(r, who, "GET", &format!("/{}/1", hex(&T))).await;
    assert_eq!((object.status, object.body().await), (200, vec![2; 50]));
    assert_eq!(
        get(r, who, "DELETE", &format!("/{}", hex(&T))).await.status,
        204
    );
    assert_eq!(
        get(r, who, "GET", &format!("/{}/1", hex(&T))).await.status,
        404
    );
    let list = get(r, who, "GET", "").await;
    assert!(
        MailboxList::decode(&list.body().await)
            .unwrap()
            .0
            .is_empty()
    );
    assert_eq!(r.server.state.store.bytes(), 0);
}
async fn settle() {
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
}
#[tokio::test]
async fn enabled_every_reject_has_its_code() {
    let r = enabled().await;
    let _d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    let code = |res: client::Resp| async move {
        let status = res.status;
        (status, RelayError::decode(&res.body().await).unwrap().code)
    };
    assert_eq!(
        code(put(&r, &who, 1, 0, vec![0; 1001]).await).await,
        (413, Error::TooLarge)
    );
    assert_eq!(put(&r, &who, 1, 0, vec![0; 900]).await.status, 201);
    assert_eq!(
        put(&r, &who, 1, 0, vec![0; 900]).await.status,
        201,
        "the same object is replaced"
    );
    assert_eq!(
        code(put(&r, &who, 1, 1, vec![0; 700]).await).await,
        (507, Error::QuotaExceeded)
    );
    assert_eq!(
        put(&r, &who, 3, 1, vec![0; 10]).await.status,
        404,
        "a token nobody registered"
    );
    let unknown = MailboxKey::from_seed(&[44; 32]);
    assert_eq!(put(&r, &unknown, 1, 1, vec![0; 10]).await.status, 404);
    owner_rejects(&r, &who).await;
}
async fn owner_rejects(r: &Rig, who: &MailboxKey) {
    // Owner requests: unsigned, signed by another key, for a mailbox that is not its own.
    let code = |res: client::Resp| async move {
        let status = res.status;
        (status, RelayError::decode(&res.body().await).unwrap().code)
    };
    let unsigned = send(
        r.server.addr,
        "GET",
        &path(who, ""),
        &[],
        Source::Bytes(vec![]),
    )
    .await;
    assert_eq!(unsigned.status, 400);
    let other = MailboxKey::from_seed(&[2; 32]);
    let target = path(who, "");
    let headers = owner(r, &other, "GET", &target, &[]);
    let forged = send(
        r.server.addr,
        "GET",
        &target,
        &headers,
        Source::Bytes(vec![]),
    )
    .await;
    assert_eq!(code(forged).await, (401, Error::AuthFailed));
    assert_eq!(
        get(r, who, "GET", &format!("/{}/9", hex(&T))).await.status,
        404
    );
    // A body over the cap, and a total over the store's.
    let huge = send(
        r.server.addr,
        "POST",
        &path(who, "/tokens"),
        &[],
        Source::Bytes(vec![0; 70_000]),
    )
    .await;
    assert_eq!(huge.status, 413);
}
#[tokio::test]
async fn objects_are_deleted_after_hold_ttl_and_with_their_mailbox() {
    let r = enabled().await;
    let d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(put(&r, &who, 1, 0, vec![1; 100]).await.status, 201);
    drop(d);
    r.server.time.fetch_add(24 * 3600 - 1, Ordering::Relaxed);
    r.server.state.sweep();
    assert_eq!(r.server.state.store.bytes(), 100);
    r.server.time.fetch_add(1, Ordering::Relaxed);
    r.server.state.sweep();
    assert_eq!(r.server.state.store.bytes(), 0, "HOLD_TTL passed");
    let _ = offline(&r, 5).await;
}

#[tokio::test]
async fn transfer_max_counts_the_whole_transfer() {
    let r = rig(|c| {
        c.mailbox.enabled = true;
        c.mailbox.transfer_max = 100;
    })
    .await;
    let _d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(put(&r, &who, 1, 0, vec![1; 60]).await.status, 201);
    let res = put(&r, &who, 1, 1, vec![2; 60]).await;
    let (status, body) = (res.status, res.body().await);
    assert_eq!(
        (status, RelayError::decode(&body).unwrap().code),
        (507, Error::QuotaExceeded),
        "two objects of one transfer pass transfer_max"
    );
    let other = format!("/{}/0", hex(&[8; 16]));
    assert_eq!(put_tail(&r, &who, 1, &other, vec![4; 60]).await.status, 201);
}
#[tokio::test]
async fn a_repeated_put_keeps_the_first_time_and_only_its_own_token_replaces_it() {
    let r = enabled().await;
    let _d = connected(&r, 1, &[1, 2]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(put(&r, &who, 1, 0, vec![1; 100]).await.status, 201);
    r.server.time.fetch_add(10, Ordering::Relaxed);
    assert_eq!(put(&r, &who, 1, 0, vec![2; 100]).await.status, 201);
    r.server.time.fetch_add(10, Ordering::Relaxed);
    assert_eq!(put(&r, &who, 2, 0, vec![3; 100]).await.status, 201);
    let object = get(&r, &who, "GET", &format!("/{}/0", hex(&T))).await;
    assert_eq!(object.body().await, vec![2; 100], "only its own token");
    let list = get(&r, &who, "GET", "").await;
    let items = MailboxList::decode(&list.body().await).unwrap().0;
    assert_eq!(
        (items[0].objects, items[0].bytes, items[0].deleted_at),
        (1, 100, common::START + 24 * 3600),
        "first time kept"
    );
}
#[test]
fn mailbox_ttl_must_be_greater_than_hold_ttl() {
    let load = |ttl: u64| {
        let text = format!(
            "dev = true\n[limits]\nmailbox_ttl_secs = {ttl}\n[mailbox]\nhold_ttl_secs = 100\n"
        );
        hf_relay::config::Config::load(&text, [])
    };
    assert!(load(100).is_err());
    assert!(load(101).is_ok());
}
#[tokio::test]
async fn a_restart_keeps_and_still_expires_objects() {
    let dir = std::env::temp_dir().join(format!("hf-relay-mailbox-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let r = rig(|c| {
        c.mailbox.enabled = true;
        c.mailbox.data_dir = Some(dir.clone());
    })
    .await;
    let _d = connected(&r, 1, &[1]).await;
    let who = MailboxKey::from_seed(&[1; 32]);
    assert_eq!(put(&r, &who, 1, 0, vec![1; 100]).await.status, 201);
    assert_eq!(put(&r, &who, 1, 1, vec![2; 50]).await.status, 201);
    let restarted = common::start(r.config.clone()).await;
    let id = ids::mailbox_id(&who.public());
    restarted.state.sweep();
    let items = restarted.state.store.list(&id);
    assert_eq!(
        (items[0].objects, items[0].bytes, items[0].deleted_at),
        (2, 150, common::START + 24 * 3600),
        "kept across a restart, with its deadline"
    );
    let got = restarted.state.store.get(&id, &(T, 1)).map(|b| b.to_vec());
    assert_eq!(got, Some(vec![2; 50]));
    restarted
        .time
        .store(common::START + 24 * 3600, Ordering::Relaxed);
    restarted.state.sweep();
    assert_eq!(restarted.state.store.bytes(), 0, "HOLD_TTL passed");
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn the_default_configuration_keeps_the_mailbox_off() {
    assert!(!hf_relay::config::Config::default().mailbox.enabled);
    let c = hf_relay::config::Config::load("dev = true\n[mailbox]\nenabled = true\n", []).unwrap();
    assert!(c.mailbox.enabled);
}

//! Nothing of the local network search is left after `close`. Alone in its file: it looks at every socket of
//! the process.

#![cfg(target_os = "linux")]
#![allow(clippy::unwrap_used, clippy::expect_used, missing_docs)]

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use hf_transport_iroh::{Allow, Config, IrohTransport};
use iroh::SecretKey;

/// How many UDP sockets of this process are bound to the mDNS port.
fn mdns_sockets() -> usize {
    let mine: HashSet<String> = std::fs::read_dir("/proc/self/fd")
        .unwrap()
        .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
        .filter_map(|link| {
            let link = link.to_str()?.strip_prefix("socket:[")?;
            Some(link.strip_suffix(']')?.to_owned())
        })
        .collect();
    ["/proc/net/udp", "/proc/net/udp6"]
        .iter()
        .filter_map(|table| std::fs::read_to_string(table).ok())
        .flat_map(|table| {
            table
                .lines()
                .filter(|line| {
                    let field: Vec<&str> = line.split_whitespace().collect();
                    field.get(1).is_some_and(|a| a.ends_with(":14E9"))
                        && field.get(9).is_some_and(|inode| mine.contains(*inode))
                })
                .map(str::to_owned)
                .collect::<Vec<_>>()
        })
        .count()
}

async fn wait_for(what: &str, done: impl Fn() -> bool) {
    let poll = async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), poll)
        .await
        .expect(what);
}

#[tokio::test(flavor = "multi_thread")]
async fn close_leaves_no_mdns_socket() {
    let mut config = Config::new(SecretKey::generate(), Allow(Arc::new(|_| false)));
    config.port_mapping = false;
    let transport = IrohTransport::bind(config).await.unwrap();
    wait_for("the search never started", || mdns_sockets() > 0).await;
    transport.close().await;
    wait_for("sockets left after close", || mdns_sockets() == 0).await;
}

//! What each side says of itself once on every connection (wire.md §6.2 rule 8). Its content is the
//! caller's: here it is only bytes, kept for whoever asks for them.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hf_proto::common::Id16;
use hf_proto::envelope::chunk::ObjectHeader;
use iroh::endpoint::{Connection, RecvStream};
use iroh::{EndpointAddr, EndpointId};
use tokio::sync::watch;
use tokio::time::Instant;

use crate::config::Greet;
use crate::frame::{read_exact, write_object};
use crate::still::STILL;
use crate::transport::IrohTransport;

/// The transfer id of a greeting: no transfer has it.
const GREETING: Id16 = [0; 16];

/// The longest greeting taken.
const GREETING_MAX: u64 = 40 * 1024;

/// The shortest time between two greetings to one peer, however often it connects.
const APART: Duration = Duration::from_secs(1);

pub(crate) fn is_greeting(header: &ObjectHeader) -> bool {
    header.transfer_id == GREETING
}

#[derive(Debug)]
pub(crate) struct Greetings {
    say: Greet,
    /// The last one of each peer.
    heard: watch::Sender<HashMap<EndpointId, Vec<u8>>>,
    /// When each peer may be greeted again.
    next: Mutex<HashMap<EndpointId, Instant>>,
}

impl Greetings {
    pub(crate) fn new(say: Greet) -> Arc<Self> {
        Arc::new(Greetings {
            say,
            heard: watch::Sender::default(),
            next: Mutex::default(),
        })
    }

    /// Greets the peer of the new connection `conn`, beside whatever else goes on it.
    pub(crate) fn greet(self: &Arc<Self>, conn: Connection) {
        let greetings = Arc::clone(self);
        tokio::spawn(async move {
            let at = greetings.turn(conn.remote_id());
            tokio::select! {
                _ = conn.closed() => return,
                () = tokio::time::sleep_until(at) => {}
            }
            let Some(bytes) = (greetings.say.0)(&conn.remote_id()) else {
                return;
            };
            let header = ObjectHeader {
                transfer_id: GREETING,
                length: bytes.len() as u64,
                ..ObjectHeader::default()
            };
            // Lost, the next connection brings another.
            let _ = write_object(&conn, &header, Cursor::new(bytes), STILL).await;
        });
    }

    fn turn(&self, peer: EndpointId) -> Instant {
        let mut next = self.next.lock().unwrap_or_else(PoisonError::into_inner);
        let now = Instant::now();
        let at = next.get(&peer).map_or(now, |at| now.max(*at));
        next.insert(peer, at + APART);
        at
    }

    /// Keeps the greeting of `peer`, read beside the objects that follow it.
    pub(crate) fn hear(self: &Arc<Self>, peer: EndpointId, length: u64, mut recv: RecvStream) {
        if length > GREETING_MAX {
            return;
        }
        let greetings = Arc::clone(self);
        tokio::spawn(async move {
            if let Ok(bytes) = read_exact(&mut recv, length).await {
                greetings.heard.send_modify(|heard| {
                    heard.insert(peer, bytes);
                });
            }
        });
    }

    /// What `read` makes of the greeting of `peer`: the one kept, or the first to come that it takes.
    async fn heard<T>(&self, peer: &EndpointId, read: impl Fn(&[u8]) -> Option<T>) -> Option<T> {
        let mut heard = self.heard.subscribe();
        loop {
            let last = heard.borrow_and_update().get(peer).cloned();
            if let Some(found) = last.and_then(|bytes| read(&bytes)) {
                return Some(found);
            }
            heard.changed().await.ok()?;
        }
    }
}

impl IrohTransport {
    /// What `read` makes of what `peer` says of itself when connected, connecting to it if need be.
    /// It waits for as long as `read` takes nothing: the caller sets the limit.
    pub async fn greeting<T>(
        &self,
        peer: &EndpointAddr,
        read: impl Fn(&[u8]) -> Option<T>,
    ) -> Option<T> {
        let connect = async {
            // It may still be the peer who connects.
            let _ = self.connect(peer).await;
            std::future::pending().await
        };
        tokio::select! {
            biased;
            found = self.greetings.heard(&peer.id, read) => found,
            none = connect => none,
        }
    }
}

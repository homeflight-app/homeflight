//! Where a send's pipe calls go: this device's own relay client, or a sender for the relay in the
//! receiver's card, made once per origin.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use hf_proto::common::{Id16, SendToken};
use hf_proto::relay::QuotaStatusHeader;
use hf_transport_relay::{ClientError, ConnectionState, RelayClient, RelayConfig, RelaySender};
use tokio::io::AsyncRead;

use crate::pipe;
use crate::state::State;

/// The longest wait for a presence answer: a send must not be held up by a relay that says nothing.
const PRESENCE_WAIT: Duration = Duration::from_secs(3);

/// The relay one send talks to.
pub(crate) enum PipeTo {
    Own(Arc<RelayClient>),
    Other(Arc<RelaySender>),
}

/// Waits while `client` is still connecting; `true` when it is up, `false` when it is down.
async fn up(client: &RelayClient) -> bool {
    let mut state = client.connection();
    loop {
        let current = *state.borrow_and_update();
        match current {
            ConnectionState::Connecting => {
                if state.changed().await.is_err() {
                    return false;
                }
            }
            ConnectionState::Up => return true,
            ConnectionState::Down => return false,
        }
    }
}

impl PipeTo {
    pub(crate) async fn send_object<R: AsyncRead + Send + Unpin + 'static>(
        &self,
        mailbox: &Id16,
        transfer: &Id16,
        n: u64,
        send_token: &SendToken,
        length: u64,
        reader: R,
    ) -> Result<Option<QuotaStatusHeader>, ClientError> {
        match self {
            PipeTo::Own(to) => {
                if !up(to).await {
                    return Err(ClientError::Transport);
                }
                to.send_object(mailbox, transfer, n, send_token, length, reader)
                    .await
            }
            PipeTo::Other(to) => {
                to.send_object(mailbox, transfer, n, send_token, length, reader)
                    .await
            }
        }
    }

    pub(crate) async fn presence(
        &self,
        mailbox: &Id16,
        send_token: &SendToken,
    ) -> Result<Option<QuotaStatusHeader>, ClientError> {
        let request = async {
            match self {
                PipeTo::Own(to) if *to.connection().borrow() == ConnectionState::Down => {
                    Err(ClientError::Transport)
                }
                PipeTo::Own(to) => to.presence(mailbox, send_token).await,
                PipeTo::Other(to) => to.presence(mailbox, send_token).await,
            }
        };
        tokio::time::timeout(PRESENCE_WAIT, request)
            .await
            .unwrap_or(Err(ClientError::Transport))
    }

    pub(crate) async fn card_query(
        &self,
        mailbox: &Id16,
        send_token: &SendToken,
        device: &Id16,
    ) -> Result<Option<Vec<u8>>, ClientError> {
        match self {
            PipeTo::Own(to) => {
                if !up(to).await {
                    return Err(ClientError::Transport);
                }
                to.card_query(mailbox, send_token, device).await
            }
            PipeTo::Other(to) => to.card_query(mailbox, send_token, device).await,
        }
    }
}

/// The senders to other relays, by origin.
#[derive(Default)]
pub(crate) struct Foreign {
    /// The URL of this device's relay.
    own: Option<String>,
    /// As this device's relay: whether `http` is taken.
    dev: bool,
    made: Mutex<HashMap<String, Arc<RelaySender>>>,
}

impl Foreign {
    pub(crate) fn new(state: &State) -> Self {
        Foreign {
            own: state.relay.as_ref().map(|r| r.url.clone()),
            dev: state.relay.as_ref().is_some_and(|r| r.dev),
            made: Mutex::default(),
        }
    }

    /// The next call to each makes a new sender: the connections of the old one may be dead.
    pub(crate) fn forget(&self) {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        made.clear();
    }

    /// `client` when `target` is on this device's relay, else the sender to its origin; `None` without
    /// that client, or for an origin whose URL is not allowed.
    pub(crate) fn pipe_to(
        &self,
        client: Option<&Arc<RelayClient>>,
        target: &pipe::Target,
    ) -> Option<PipeTo> {
        if self.own.as_deref() == Some(target.origin.as_str()) {
            return client.cloned().map(PipeTo::Own);
        }
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(sender) = made.get(&target.origin) {
            return Some(PipeTo::Other(Arc::clone(sender)));
        }
        let mut config = RelayConfig::new(target.origin.clone(), target.origin.clone());
        config.dev = self.dev;
        let sender = Arc::new(RelaySender::new(config).ok()?);
        made.insert(target.origin.clone(), Arc::clone(&sender));
        Some(PipeTo::Other(sender))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use hf_crypto::keys::{MailboxKey, NodeKey};
    use hf_transport_relay::{ClientError, RelayClient, RelayConfig, RelayKeys};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use tokio::time::timeout;

    use super::PipeTo;

    /// A client of a relay on `listener` that has not answered yet.
    fn client(listener: &TcpListener) -> PipeTo {
        let url = format!("http://{}", listener.local_addr().unwrap());
        let mut config = RelayConfig::new(url.clone(), url);
        config.dev = true;
        let keys = RelayKeys {
            mailbox: MailboxKey::from_seed(&[1; 32]),
            node: NodeKey::from_seed(&[2; 32]),
        };
        let (client, _events) = RelayClient::connect_background(config, keys, &[]).unwrap();
        PipeTo::Own(Arc::new(client))
    }

    async fn put(to: &PipeTo) -> Result<(), ClientError> {
        let body = std::io::Cursor::new(vec![0]);
        let sent = to.send_object(&[3; 16], &[4; 16], 0, &[5; 16], 1, body);
        sent.await.map(drop)
    }

    #[tokio::test]
    async fn a_send_waits_while_the_relay_is_not_ready_and_fails_once_it_is_down() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let to = client(&listener);
        let (mut live, _) = listener.accept().await.unwrap();
        // The upgrade stays unanswered; any other request is answered at once.
        tokio::spawn(async move {
            while let Ok((mut other, _)) = listener.accept().await {
                let _ = other.read(&mut [0u8; 1024]).await;
                let none =
                    b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = other.write_all(none).await;
            }
        });
        assert!(
            timeout(Duration::from_millis(500), put(&to)).await.is_err(),
            "did not wait"
        );
        let mut request = [0u8; 1024];
        let _ = live.read(&mut request).await.unwrap();
        live.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
        let sent = timeout(Duration::from_secs(5), put(&to)).await;
        assert_eq!(sent.unwrap(), Err(ClientError::Transport));
        // No request is made: one would be answered 404, which is "not there".
        let asked = timeout(Duration::from_secs(1), to.presence(&[3; 16], &[5; 16])).await;
        assert_eq!(asked.unwrap(), Err(ClientError::Transport));
    }
}

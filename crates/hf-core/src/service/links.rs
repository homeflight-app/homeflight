//! The connections of this home: one iroh endpoint and one live relay connection, shared by receiving
//! and sending. A second live connection on the same mailbox would evict the first one.

use std::sync::Arc;
use std::time::Duration;

#[cfg(feature = "iroh")]
use hf_transport_iroh::IrohTransport;
use hf_transport_relay::RelayClient;
use tokio::sync::{Notify, broadcast, oneshot, watch};
use tokio::task::JoinHandle;

use crate::api::Core;
use crate::error::Error;
#[cfg(feature = "iroh")]
use crate::net;
use crate::pipe;
use crate::send::Via;
use crate::service::foreign::{Foreign, PipeTo};
use crate::service::moved::Moved;
use crate::source::{Incoming, Source};
use crate::state::State;

/// The longest answer read: a control envelope (§13 gives a forwarded one as much).
const REPLY_MAX: usize = 64 * 1024;

/// Answers held for a send that is busy pushing.
const REPLIES: usize = 64;

/// How long a send waits for the service to have connections.
const CONNECT_WAIT: Duration = Duration::from_secs(10);

/// This device's iroh endpoint.
#[cfg(feature = "iroh")]
pub type Endpoint = Arc<IrohTransport>;

/// A build without iroh: what stands where the endpoint would be. Nothing goes or comes through it.
#[cfg(not(feature = "iroh"))]
#[derive(Clone)]
pub struct Endpoint;

#[cfg(feature = "iroh")]
async fn bind(state: &State, core: Option<&Core>) -> Result<Endpoint, Error> {
    use crate::state::Store;

    let Some(core) = core else {
        return Ok(Arc::new(net::bind(state).await?));
    };
    // Read at each connection: a device may have been removed since.
    let inner = Arc::downgrade(&core.inner);
    let current = move || inner.upgrade()?.store.load().ok();
    let bound = net::bind_for(state, current, core.inner.round.subscribe());
    bound.await.map(Arc::new)
}

#[cfg(not(feature = "iroh"))]
#[allow(clippy::unused_async)]
async fn bind(_state: &State, _core: Option<&Core>) -> Result<Endpoint, Error> {
    Ok(Endpoint)
}

#[cfg(feature = "iroh")]
async fn close(endpoint: &Endpoint) {
    endpoint.close().await;
}

#[cfg(not(feature = "iroh"))]
#[allow(clippy::unused_async)]
async fn close(_endpoint: &Endpoint) {}

/// An endpoint that is closed when nobody takes it.
pub(crate) struct Kept(pub(crate) Option<Endpoint>);

impl Kept {
    /// The endpoint, when it was bound for `old` and serves `new` as it is; else it is closed.
    #[cfg_attr(not(feature = "iroh"), allow(unused_mut))]
    pub(crate) async fn serve(mut self, old: &State, new: &State) -> Option<Endpoint> {
        #[cfg(feature = "iroh")]
        if net::serves(old, new) {
            return self.0.take();
        }
        let _ = (old, new);
        self.close().await;
        None
    }

    pub(crate) async fn close(mut self) {
        if let Some(endpoint) = self.0.take() {
            close(&endpoint).await;
        }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if let (Some(endpoint), Ok(runtime)) =
            (self.0.take(), tokio::runtime::Handle::try_current())
        {
            runtime.spawn(async move { close(&endpoint).await });
        }
    }
}

/// The connections, opened from one state. The relay client reconnects by itself and registers the
/// tokens again. What arrives is read from the [`Source`] that [`Links::open`] returns with them.
pub(crate) struct Links {
    iroh: Option<Endpoint>,
    relay: Option<Arc<RelayClient>>,
    foreign: Foreign,
    pub(crate) moved: Arc<Moved>,
}

impl Links {
    /// Binds the endpoint first when `direct` asks for it and none is `kept`, then opens the relay if this home has one.
    /// The endpoint is usable at once; with `direct`, the relay connects and retries on its own.
    pub(crate) async fn open(
        state: &State,
        direct: bool,
        connected: Arc<Notify>,
        moved: Arc<Moved>,
        core: Option<&Core>,
        kept: Option<Endpoint>,
    ) -> Result<(Arc<Self>, Source), Error> {
        let iroh = match kept {
            None if direct => Some(bind(state, core).await?),
            kept => kept,
        };
        let inbox = match &state.relay {
            None => Ok(None),
            // Without iroh there is no other way to use while the relay connects.
            Some(_) if direct && cfg!(feature = "iroh") => {
                pipe::Receiver::open_background(state, connected, core).map(Some)
            }
            Some(_) => pipe::Receiver::open_for(state, connected, core)
                .await
                .map(Some),
        };
        // A failed open must not leave its endpoint running and taking objects.
        let inbox = match inbox {
            Ok(inbox) => inbox,
            Err(error) => {
                if let Some(iroh) = &iroh {
                    close(iroh).await;
                }
                return Err(error);
            }
        };
        let relay = inbox.as_ref().map(pipe::Receiver::outbox);
        let source = Source::new(iroh.clone(), inbox, Arc::clone(&moved));
        let links = Links {
            iroh,
            relay,
            foreign: Foreign::new(state),
            moved,
        };
        Ok((Arc::new(links), source))
    }

    pub(crate) fn iroh(&self) -> Option<Endpoint> {
        self.iroh.clone()
    }

    pub(crate) fn relay(&self) -> Option<Arc<RelayClient>> {
        self.relay.clone()
    }

    /// What [`Core::look_now`] does to them.
    pub(crate) fn look_now(&self) {
        self.foreign.forget();
        if let Some(relay) = &self.relay {
            relay.look_now();
        }
        #[cfg(feature = "iroh")]
        if let Some(iroh) = self.iroh() {
            tokio::spawn(async move { iroh.look_now().await });
        }
    }

    /// Where the pipe calls of a send to `target` go.
    pub(crate) fn pipe_to(&self, target: &pipe::Target) -> Option<PipeTo> {
        self.foreign.pipe_to(self.relay.as_ref(), target)
    }
}

/// Whether `object` is small enough, and placed, to be an answer to a send.
pub(crate) fn may_answer(object: &Incoming) -> bool {
    object.n == 0 && object.bytes.len() <= REPLY_MAX
}

/// The channel the receiving side hands answers to the sends on.
pub(crate) fn channel() -> broadcast::Sender<Vec<u8>> {
    broadcast::channel(REPLIES).0
}

/// Where a send takes its connections from.
#[derive(Clone)]
pub(crate) enum Wire {
    /// Its own.
    Own(Arc<Links>),
    /// Those the running service has now.
    Service(watch::Receiver<Option<Arc<Links>>>),
}

impl Wire {
    /// The connections of this moment; do not keep them, the service replaces them.
    pub(crate) async fn links(&self) -> Result<Arc<Links>, Error> {
        match self {
            Wire::Own(links) => Ok(Arc::clone(links)),
            Wire::Service(current) => {
                let mut current = current.clone();
                let open = current.wait_for(Option::is_some);
                let found = tokio::time::timeout(CONNECT_WAIT, open).await;
                let found = found.ok().and_then(Result::ok).and_then(|l| l.clone());
                found.ok_or_else(|| Error::Iroh("not connected".into()))
            }
        }
    }
}

/// The connections of a send with no service: its own, with a task that reads them for answers.
pub(crate) struct Own {
    pub(crate) wire: Wire,
    pub(crate) replies: broadcast::Receiver<Vec<u8>>,
    stop: oneshot::Sender<()>,
    pump: JoinHandle<()>,
}

impl Own {
    pub(crate) async fn open(state: &State, via: Via) -> Result<Self, Error> {
        let direct = !matches!(via, Via::Relay);
        let (links, mut source) =
            Links::open(state, direct, Arc::default(), Arc::default(), None, None).await?;
        let control = channel();
        let replies = control.subscribe();
        let (stop, mut stopped) = oneshot::channel();
        let pump = tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = &mut stopped => break,
                    object = source.next() => {
                        let Ok(object) = object else { break };
                        if may_answer(&object) {
                            // No one listens once the send ended.
                            let _ = control.send(object.bytes.clone());
                        }
                    }
                }
            }
            source.close().await;
        });
        Ok(Own {
            wire: Wire::Own(links),
            replies,
            stop,
            pump,
        })
    }

    /// Ends both ways in.
    pub(crate) async fn close(self) {
        drop(self.wire);
        let _ = self.stop.send(());
        let _ = self.pump.await;
    }
}

#[cfg(not(feature = "iroh"))]
impl Core {
    /// A build without iroh dials nobody.
    pub(crate) async fn dialling<T>(&self, _links: &Links, work: impl Future<Output = T>) -> T {
        work.await
    }
}

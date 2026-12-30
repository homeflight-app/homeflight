//! The second try of a push that was cut under a receiver that was there.

use std::time::{Duration, Instant};

use hf_proto::common::Id16;

use crate::api::Core;
use crate::error::Error;
use crate::links::CONNECT_TIMEOUT;
use crate::outgoing::Spool;
use crate::peer::{self, Peer};
use crate::send::Via;
use crate::state::{self, State, Store};

/// How long a receiver that starts its round over is given to be back.
const AGAIN: Duration = Duration::from_secs(2);

/// How long the direct path has to connect before the pipe takes a send to a device that is there.
const DIRECT_FIRST: Duration = Duration::from_secs(2);
/// The most bytes the pipe takes instead of a direct path that is only slow to connect: it has a daily limit.
const LIGHT: u64 = 32 * 1024 * 1024;

/// The way of the second try, after a first that `took` so long and had `delivered` so many objects. A direct
/// path that did not connect is not waited for twice: it would take as long again.
fn second(live: bool, delivered: u64, took: Duration) -> Via {
    if live && delivered == 0 && took >= CONNECT_TIMEOUT {
        Via::Relay
    } else {
        Via::Auto
    }
}

impl Core {
    /// [`Core::push_by`] by every way when the other side is `live`, else by the direct path. A `live`
    /// one that cuts it is tried once more: it drops its connections when it takes a new card, a
    /// pairing or a relay, and the queue's next look is far off. So is one that was not there and was
    /// heard during the try, unless the relay is to `rest`.
    pub(super) async fn push_live(
        &self,
        live: bool,
        rest: bool,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
    ) -> Result<(), Error> {
        let (started, name) = (Instant::now(), hex::encode(id));
        let pushed = if live {
            self.push_soon(&Via::Auto, state, peer, id, spool).await
        } else {
            let moved = spool.moved().subscribe();
            // Only while nothing of it has left.
            let heard = async {
                while rest || *moved.borrow() != 0 || !self.inner.queue.missed().contains(&name) {
                    tokio::time::sleep(DIRECT_FIRST / 20).await;
                }
            };
            tokio::select! {
                biased;
                pushed = self.push_by(&Via::Direct, state, peer, id, spool) => pushed,
                () = heard => Err(Error::Iroh("the other side came back".into())),
            }
        };
        let came = !live && !rest && self.inner.queue.missed().remove(&name);
        if !(live || came) || !matches!(pushed, Err(Error::Iroh(_) | Error::Relay(_))) {
            return pushed;
        }
        if live {
            tokio::time::sleep(AGAIN).await;
        }
        // It may have been cut for a newer card or relay: read both again. A hold keeps its own card.
        let Ok(state) = self.inner.store.load() else {
            return pushed;
        };
        let identity = hex::encode(peer.prekey.identity);
        // A device removed meanwhile is sent nothing more.
        let newer = (!spool.is_hold()).then(|| peer::find(&state, &identity, state::now()));
        let peer = match &newer {
            None => peer,
            Some(Ok(found)) => found,
            Some(Err(_)) => return pushed,
        };
        let via = second(live, spool.delivered(), started.elapsed());
        self.push_soon(&via, &state, peer, id, spool).await
    }

    /// [`Core::push_by`], where a light send by every way goes by the pipe when the direct path does not connect
    /// within [`DIRECT_FIRST`]. The way is picked before anything is sent, so nothing under way is cut.
    /// One cut before is no light one: its receiver may be asking for the rest, which would leave twice.
    async fn push_soon(
        &self,
        via: &Via,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
    ) -> Result<(), Error> {
        let connect = tokio::time::timeout(DIRECT_FIRST, self.connect_direct(state, peer));
        let light = spool.delivered() == 0 && spool.bytes() <= LIGHT;
        if light && matches!(via, Via::Auto) && connect.await != Ok(true) {
            // It is dialled again beside the pipe, with all its time: the next sends find it connected.
            let (core, to) = (self.clone(), (state.clone(), peer.clone()));
            self.spare(async move { _ = core.connect_direct(&to.0, &to.1).await });
            let piped = self.push_by(&Via::Relay, state, peer, id, spool).await;
            if !matches!(piped, Err(Error::QuotaToday { .. })) {
                return piped;
            }
            // The pipe takes no more today: the direct path has all its time.
        }
        self.push_by(via, state, peer, id, spool).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_direct_path_that_did_not_connect_is_waited_for_once() {
        let short = Duration::from_secs(3);
        assert!(matches!(second(true, 0, CONNECT_TIMEOUT), Via::Relay));
        assert!(matches!(second(true, 0, short), Via::Auto));
        assert!(matches!(second(true, 1, CONNECT_TIMEOUT), Via::Auto));
        // The relay did not say that it was there.
        assert!(matches!(second(false, 0, CONNECT_TIMEOUT), Via::Auto));
    }
}

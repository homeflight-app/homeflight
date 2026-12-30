//! Tells whoever watches a send that the relay's limit for today is spent. The pipe refuses with an error, but
//! by iroh the relay only stops carrying, and the send would insist without a word.

use std::convert::Infallible;
use std::time::Duration;

use hf_proto::common::Id16;
use tokio::sync::watch;

use super::Via;
use crate::error::{Error, at_utc};
use crate::outgoing::Spool;
use crate::peer::Peer;
use crate::pipe::{self, Target};
use crate::report::Report;
use crate::route::{self, Route, SendPlan};
use crate::service::links::Wire;
use crate::state::State;

/// How long nothing moves before the relay is asked.
const QUIET: Duration = Duration::from_secs(10);

/// [`route::push_transfer`], saying meanwhile that the limit is spent.
pub(super) async fn push(
    via: &Via,
    state: &State,
    peer: &Peer,
    transfer: Id16,
    spool: &mut Spool,
    report: &dyn Report,
    plan: SendPlan,
) -> Result<Route, Error> {
    let target = pipe::target(state, &peer.prekey.identity, peer.token);
    let told = tell(plan.wire.clone(), spool.moved().subscribe(), report);
    let sent = route::push_transfer(via, state, peer, transfer, spool, report, plan);
    let Ok(target) = target else {
        return sent.await;
    };
    tokio::select! {
        sent = sent => sent,
        never = told(target) => match never {},
    }
}

/// Says it once, when nothing has moved for a while and the receiver has nothing left today.
fn tell(
    wire: Wire,
    mut moved: watch::Receiver<u64>,
    report: &dyn Report,
) -> impl AsyncFnOnce(Target) -> Infallible {
    async move |to: Target| {
        loop {
            match tokio::time::timeout(QUIET, moved.changed()).await {
                Ok(Ok(())) => continue,
                Ok(Err(_)) => break,
                Err(_) => {}
            }
            let links = wire.links().await.ok();
            let Some(relay) = links.and_then(|links| links.pipe_to(&to)) else {
                continue;
            };
            if let Ok(Some(quota)) = relay.presence(&to.mailbox, &to.token).await
                && quota.left == 0
            {
                report.say(&format!(
                    "the relay's limit for today is reached; it resets at {}. Until then this send can only go on by a direct connection",
                    at_utc(quota.resets),
                ));
                break;
            }
        }
        std::future::pending().await
    }
}

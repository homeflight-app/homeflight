//! One push of a send: what is asked of the relay and which way it goes.

use std::time::Duration;

use hf_delivery::{PlanInput, SendState, WaitReason};
use hf_proto::common::Id16;
use tokio::sync::watch;

use super::knobs::{stall_limit, unstalled};
use crate::api::Core;
use crate::error::Error;
use crate::outgoing::Spool;
use crate::peer::Peer;
use crate::pipe;
use crate::report::Silent;
use crate::route::{self, Patience, SendPlan};
use crate::send::Via;
use crate::service::links::Wire;
use crate::state::{self, State};

/// How long the relay has to answer before the direct path is tried beside the questions.
const QUICK: Duration = Duration::from_millis(500);

/// What the questions about the other side end with.
enum Said {
    Live,
    /// A phone to wake.
    Asleep(Box<PlanInput>),
    /// A guardian took the send just now.
    Held,
    Off,
}

impl Core {
    /// [`Core::try_push`] for a hold, which nobody is told of, given up when it stalls.
    pub(crate) async fn push_held(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
    ) -> Result<(), Error> {
        let moved = spool.moved().subscribe();
        let mut rest = None;
        let push = Box::pin(self.try_push(state, peer, id, spool, false, &mut rest));
        let pushed = unstalled(push, moved, stall_limit()).await;
        pushed.unwrap_or_else(|| Err(Error::Iroh("no progress".into())))
    }

    /// One push: by every way when the relay says the other side is connected, else only if the
    /// direct path answers. It succeeds only with the `ack`: a send a guardian took just now is an error.
    /// A `resting` send asks the relay and the guardians nothing. A sleeping phone is
    /// [`Core::push_sleeping`]'s, which says in `rest` what the send waits as.
    /// The direct path never waits for the relay: see [`Core::beside`].
    pub(super) async fn try_push(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
        resting: bool,
        rest: &mut Option<SendState>,
    ) -> Result<(), Error> {
        // A `Wire` waits for the connections, not for the relay.
        Wire::Service(self.inner.links.subscribe()).links().await?;
        let mut said = Said::Off;
        if !resting {
            let moved = spool.moved().subscribe();
            let first = tokio::select! {
                biased;
                said = self.ask(state, peer, id, spool, rest) => Some(said),
                () = self.beside(state, peer, moved) => None,
            };
            said = if let Some(said) = first {
                said
            } else {
                let direct = self.push_by(&Via::Direct, state, peer, id, spool).await;
                if !matches!(direct, Err(Error::Iroh(_) | Error::Relay(_))) {
                    return direct;
                }
                // It was cut: from here on, as if it had not been there.
                self.ask(state, peer, id, spool, rest).await
            };
        }
        let live = match said {
            Said::Asleep(input) => {
                return self
                    .push_sleeping(state, peer, id, spool, &input, rest)
                    .await;
            }
            Said::Held => return Err(Error::Iroh("held by a guardian".into())),
            Said::Live => true,
            Said::Off => false,
        };
        self.push_live(live, resting, state, peer, id, spool).await
    }

    /// Ends once `peer` is connected by the direct path, for a relay that has not answered by [`QUICK`];
    /// never when something of the send has `moved`, to a mailbox or a guardian: no second copy goes then.
    async fn beside(&self, state: &State, peer: &Peer, moved: watch::Receiver<u64>) {
        tokio::time::sleep(QUICK).await;
        while !self.connect_direct(state, peer).await {
            tokio::time::sleep(QUICK).await;
        }
        if *moved.borrow() != 0 {
            std::future::pending::<()>().await;
        }
    }

    /// What the relay and the guardians say of `peer`; the send may be left with one of them.
    async fn ask(
        &self,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
        rest: &mut Option<SendState>,
    ) -> Said {
        let target = pipe::target(state, &peer.prekey.identity, peer.token);
        let links = Wire::Service(self.inner.links.subscribe()).links().await;
        let relay = target.ok().zip(links.ok());
        let relay = relay.and_then(|(to, links)| Some((links.pipe_to(&to)?, to)));
        if let Some((relay, to)) = relay
            && let Ok(Some(_)) = relay.presence(&to.mailbox, &to.token).await
        {
            self.spend(&hex::encode(peer.prekey.identity), state::now())
                .await;
            return Said::Live;
        }
        let mailed = self.mail(state, peer, id, spool).await;
        if mailed {
            *rest = Some(SendState::Waiting(WaitReason::OpensApp));
        }
        if let Some(input) = self.sleeping(state, peer, spool).await {
            return Said::Asleep(Box::new(input));
        }
        if !mailed && self.target_off(state, peer, id, spool).await {
            return Said::Held;
        }
        Said::Off
    }

    /// One try by the way `via`, with the service's connections and no patience.
    pub(crate) async fn push_by(
        &self,
        via: &Via,
        state: &State,
        peer: &Peer,
        id: Id16,
        spool: &mut Spool,
    ) -> Result<(), Error> {
        let patience = Patience {
            retry_for: Duration::ZERO,
        };
        let plan = SendPlan {
            patience,
            wire: Wire::Service(self.inner.links.subscribe()),
            replies: self.inner.control.subscribe(),
        };
        route::push_transfer(via, state, peer, id, spool, &Silent, plan).await?;
        Ok(())
    }
}

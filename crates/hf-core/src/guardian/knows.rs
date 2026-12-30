//! Whether an own guardian knows the own device a send is for: two own devices are paired one by one, so
//! the sender may know both and they not each other, and a guardian refuses a hold for a stranger. It is
//! told by the guardian's answer to a card query about the target (wire.md §8.9 rule 3), or by a hold of
//! the target's it kept. Only then is it named to the user.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use hf_crypto::ids::device_id;
use hf_crypto::prekey_box;

use crate::api::Core;
use crate::peer::Peer;
use crate::pipe;
use crate::state::{self, State};

/// How long a yes counts, and how long no answer does: the two may be paired at any moment.
const YES: u64 = 24 * 3600;
const NO: u64 = 5;

/// The longest one is asked for, while the user looks at the forecast.
const ASK: Duration = Duration::from_secs(2);

/// By guardian and target, hex: what was found, and until when it counts. In memory only.
#[derive(Default)]
pub(crate) struct Knows(Mutex<HashMap<(String, String), (bool, u64)>>);

impl Knows {
    pub(crate) fn said(&self, guardian: &str, target: &str, yes: bool, now: u64) {
        let until = now + if yes { YES } else { NO };
        let mut all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.insert((guardian.to_owned(), target.to_owned()), (yes, until));
    }

    /// What was said, while it counts.
    pub(crate) fn held(&self, guardian: &str, target: &str, now: u64) -> Option<bool> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let said = all.get(&(guardian.to_owned(), target.to_owned()));
        said.filter(|(_, until)| now < *until).map(|(yes, _)| *yes)
    }
}

impl Core {
    /// Whether the own device `guardian`, which is connected, is known to know `target`. One that does
    /// not answer, as every version before this question, is not.
    pub(crate) async fn knows(&self, state: &State, guardian: &Peer, target: &Peer) -> bool {
        let of = |peer: &Peer| hex::encode(peer.prekey.identity);
        let (who, whom, now) = (of(guardian), of(target), state::now());
        if let Some(said) = self.inner.queue.knows.held(&who, &whom, now) {
            return said;
        }
        let about = device_id(&target.prekey.identity);
        let asked = async {
            let to = pipe::target(state, &guardian.prekey.identity, guardian.token).ok()?;
            let links = self.inner.links.borrow().clone();
            let relay = links?.pipe_to(&to)?;
            let head = relay.card_query(&to.mailbox, &to.token, &about).await;
            let prekey = prekey_box::open(&to.token, &about, &head.ok()??).ok()?;
            (prekey.unverified().identity == target.prekey.identity).then_some(())
        };
        let yes = matches!(tokio::time::timeout(ASK, asked).await, Ok(Some(())));
        self.inner.queue.knows.said(&who, &whom, yes, now);
        yes
    }
}

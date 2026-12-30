//! Waking a person's phone to tell it the token that replaces the one it has (§3.5 rule 6): with the old one it
//! can ask for nothing, so once its wake tokens are over it could not wake this device.

use hf_crypto::random;
use hf_delivery::plan::{Presence, TargetKind};
use hf_proto::common::Id16;

use super::notice::{Said, notice};
use super::wake::{FETCH_PIPE, Wake};
use crate::api::Core;
use crate::peer;
use crate::state::{self, Device, Store};

/// The least seconds after each ring of one rotation; after as many and one more there is none.
const GAPS: [u64; 3] = [600, 3600, 24 * 3600];

/// Whether `person` may be rung at `now` for the token issued last.
fn may_ring(person: &Device, now: u64) -> bool {
    let Some(before) = person.rotate_rings.checked_sub(1) else {
        return true;
    };
    let gap = GAPS.get(usize::from(before));
    gap.is_some_and(|gap| now.abs_diff(person.rotate_rung) >= *gap)
}

impl Core {
    /// Rings the sleeping phone of the person `identity`, hex, for its new token, if it may be; whether the
    /// relay takes it for that phone now.
    pub(crate) async fn wake_to_tell(&self, identity: &str) -> bool {
        let now = state::now();
        let Ok(mut state) = self.inner.store.load() else {
            return false;
        };
        // Nobody else is woken: not a person not accepted, nor one of a relation that ended.
        let person = state.trusted_device(identity);
        if !person.is_some_and(|person| may_ring(person, now)) {
            return false;
        }
        let Ok(input) = self.plan_input(&state, identity, 0).await else {
            return false;
        };
        // On an iPhone or iPad only the open app takes the token: the ring would be a notification for nothing.
        let takes = input.recipient.wake && input.recipient.kind != TargetKind::Ios;
        if input.presence != Presence::Asleep || !takes {
            return false;
        }
        if self.ask_guardians(&state, identity, &input).await
            && let Ok(newer) = self.inner.store.load()
        {
            state = newer;
        }
        let (Ok(peer), Ok(id)) = (
            peer::find(&state, identity, now),
            random::bytes::<{ size_of::<Id16>() }>(),
        ) else {
            return false;
        };
        let Ok(notice) = notice(&state, &peer, id, FETCH_PIPE, &Said::default()) else {
            return false;
        };
        let wake = self.wake_phone(&state, &peer, id, FETCH_PIPE, notice).await;
        let open = matches!(wake, Ok(Wake::Push));
        // One held back for another wake, or that failed on this device, rang nothing.
        if !self.wake_log().asked(&hex::encode(id)) {
            return open;
        }
        let counted = self.change_peer(identity, |state, at| {
            let person = &mut state.devices[at];
            person.rotate_rings = person.rotate_rings.saturating_add(1);
            person.rotate_rung = now;
        });
        counted.await.is_ok() && open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_rotation_rings_four_times_at_most_and_further_apart() {
        let mut person = Device::default();
        let (mut rung, start) = (Vec::new(), 1_000_000);
        for at in (0..60 * 24 * 3600).step_by(60) {
            if may_ring(&person, start + at) {
                person.rotate_rings += 1;
                person.rotate_rung = start + at;
                rung.push(at);
            }
        }
        assert_eq!(rung, [0, 600, 4200, 90600]);
    }
}

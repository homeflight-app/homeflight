//! One object on its way, and which ones go.

use std::time::Duration;

use hf_delivery::SendState;

use super::{PROBE_WAIT, Round, Route};
use crate::control::Verdict;
use crate::error::Error;
use crate::links::Link;
use crate::outgoing::Spool;

/// The objects of a pass: the `head`, and those not taken yet with the overlap before them.
pub(super) fn positions(spool: &Spool, head: bool) -> impl Iterator<Item = u64> + use<> {
    let (taken, total) = (spool.delivered(), 1 + spool.len() as u64);
    let from = if taken >= total {
        total
    } else {
        taken.saturating_sub(spool.overlap)
    };
    let start = if head { from.max(1) } else { from };
    std::iter::once(0).filter(move |_| head).chain(start..total)
}

impl<F: FnMut()> Round<'_, '_, F> {
    /// The receiver's answer after the last object, within the watch's wait. The `ack` may have been lost:
    /// the head alone, which a receiver that has it all answers with another, goes again after
    /// [`PROBE_WAIT`], and each time after twice as long.
    pub(super) async fn hear_asking<L: Link>(&mut self, link: &mut L) -> Result<Verdict, Error> {
        let mut left = self.watch.as_ref().map_or(Duration::ZERO, |w| w.wait);
        let mut step = PROBE_WAIT;
        loop {
            let verdict = self.hear(link, step.min(left)).await?;
            left = left.saturating_sub(step);
            if verdict != Verdict::Ignored || left.is_zero() {
                return Ok(verdict);
            }
            step *= 2;
            let (n, head) = self.spool.object_at(0)?;
            if let Some(watch) = self.watch.as_mut() {
                watch.asked.put(n);
            }
            // One that does not go changes nothing: the answer may still come.
            let _ = tokio::time::timeout(PROBE_WAIT, link.send(n, head)).await;
        }
    }

    /// Sends one object, telling its progress.
    pub(super) async fn put<L: Link>(
        &self,
        link: &mut L,
        pos: u64,
        n: u64,
        bytes: Vec<u8>,
    ) -> Result<Route, Error> {
        let length = bytes.len() as u64;
        let mut moved = self.spool.moved().subscribe();
        let mut told = None;
        let sending = link.send(n, bytes);
        tokio::pin!(sending);
        loop {
            tokio::select! {
                biased;
                sent = &mut sending => return sent,
                _ = moved.changed() => {}
            }
            if let Some(percent) = self.spool.percent_at(pos, length)
                && told != Some(percent)
            {
                told = Some(percent);
                self.spool.tell(SendState::Sending(percent));
            }
        }
    }
}

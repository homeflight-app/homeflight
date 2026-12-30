//! One object served, and the last ones of a round that ends to start over: what its ways in had taken
//! when something changed is served by the same rules, for its sender was told that it arrived.

use std::time::Duration;

use tokio::sync::mpsc::UnboundedReceiver;
use tokio::time::Instant;

use super::{Flow, Shell, end_once, heard, lost, mail, post, tell_waiting};
use crate::error::Error;
use crate::guardian;
use crate::source::{Incoming, Source};
use crate::transfers::{Context, Outcome, Transfers};

/// The longest a round goes on once it is over, its last answers included.
const LAST: Duration = Duration::from_millis(1500);

/// The most objects it still serves: whoever keeps sending does not put the new round off.
const MOST: usize = 32;

/// Serves what was already taken and lets the answers out, both within [`LAST`]. Nothing more is
/// written once a relation ended.
pub(super) async fn serve<'a>(
    source: &mut Source,
    active: &mut Transfers<'a>,
    ctx: &Context<'a>,
    shell: &Shell<'_>,
    messages: &mut UnboundedReceiver<String>,
    once: bool,
) -> Result<Flow, Error> {
    // What is sent from now on waits for the next round's connections: these are about to close.
    shell.core.disconnected();
    let until = Instant::now() + LAST;
    let over = |quiet: bool| lost(shell) || quiet && shell.replier.idle();
    for _ in 0..MOST {
        if lost(shell) {
            break;
        }
        let Some(object) = source.rest(until, over).await else {
            break;
        };
        if lost(shell) || heard(shell, &object) {
            continue;
        }
        if let Some(flow) = serve_one(shell, active, ctx, object, messages, once).await? {
            return Ok(flow);
        }
        tokio::task::yield_now().await;
    }
    Ok(Flow::Restart)
}

/// Serves one object that answers no send; `Some` when the round is over.
pub(super) async fn serve_one<'a>(
    shell: &Shell<'_>,
    active: &mut Transfers<'a>,
    ctx: &Context<'a>,
    object: Incoming,
    messages: &mut UnboundedReceiver<String>,
    once: bool,
) -> Result<Option<Flow>, Error> {
    // Nothing of an ended relation is written: this round still has its token.
    if lost(shell) {
        return Ok(Some(Flow::Restart));
    }
    let (core, replier) = (shell.core, shell.replier);
    if !object.bytes.is_empty() && guardian::take(core, shell.state, &object, replier) {
        return Ok(None);
    }
    let mine = active.is_active(&object.transfer);
    let outcome = active.serve(&object, ctx, std::time::Instant::now());
    let sending = post(core, replier, active);
    tell_waiting(shell, active);
    match outcome {
        Ok(Outcome::Refused) => {
            let out = shell.report;
            out.say(if active.disk_away() {
                "the disk of the folder is away: object discarded, asked for again when it is back"
            } else {
                "too many transfers in progress: object discarded"
            });
        }
        Err(e) if once && mine => return Err(e),
        outcome => {
            if mail::told(shell, active, outcome).0 && once {
                return Ok(Some(end_once(sending, messages, shell.report).await));
            }
        }
    }
    Ok(None)
}

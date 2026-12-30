//! The pair watch of a link invitation (wire §9.2 rule 6), which only a phone posts: the relay wakes
//! it when the link is opened while no connection of its own holds the channel.

use hf_proto::common::{Ext, Id16};
use hf_proto::control::WakeNotice;
use hf_proto::pairing::Invite;
use hf_proto::relay::WatchRequest;

use super::tokens::mint_self;
use super::watch::{OPEN_APP, seal_own_notice, sender};
use crate::api::Core;
use crate::channel::{self, Ws};
use crate::error::Error;
use crate::invitations::StoredInvitation;
use crate::state::{self, Relay, State};

/// What the notice of an invitation's watch names in place of a transfer: the invitation's id, padded
/// with zeros.
fn named(id: &str) -> Result<Id16, Error> {
    let mut transfer = Id16::default();
    hex::decode_to_slice(id, &mut transfer[..8])?;
    Ok(transfer)
}

impl Core {
    /// Posts, or replaces, the pair watch of `kept`.
    ///
    /// # Errors
    /// `Usage` on a device without a push registration; `Relay`, `Io`, `Json` and `Proto`.
    pub(crate) async fn post_pair_watch(
        &self,
        kept: &StoredInvitation,
        invite: &Invite,
    ) -> Result<(), Error> {
        let state = self.watcher().await?;
        let token = state::token(&kept.watch)?;
        let wake = mint_self(self, kept.expires).await?;
        let expires = kept.expires.min(wake.expires);
        let notice = WakeNotice {
            transfer: named(&kept.id)?,
            files: 0,
            bytes: 0,
            fetch: OPEN_APP,
            media_type: None,
            sender: None,
            ext: Ext::default(),
        };
        let body = WatchRequest {
            expires,
            notice: Some(seal_own_notice(&state, &notice, expires, state::now())?),
            token: Some(wake),
            ..WatchRequest::default()
        };
        let relay = sender(&state, &invite.relay)?;
        relay
            .pair_watch(&invite.channel(), &token, body.encode())
            .await?;
        Ok(())
    }

    /// The invite's channel. A phone shows its watch's token, so that its own connection wakes nobody.
    pub(crate) async fn invite_channel(
        &self,
        state: &State,
        kept: &StoredInvitation,
        invite: &Invite,
    ) -> Result<Ws, Error> {
        if state.push.is_some() && !kept.watch.is_empty() {
            let token = state::token(&kept.watch)?;
            let relay = sender(state, &invite.relay)?;
            return Ok(relay.pair_channel(&invite.channel(), &token).await?);
        }
        let own = state.relay.clone().unwrap_or_default();
        let relay = Relay {
            url: invite.relay.clone(),
            ..own
        };
        channel::connect(&relay, &format!("/v1/pair/{}", invite.channel())).await
    }
}

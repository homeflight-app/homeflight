//! The ways a transfer in progress is let go: it makes no progress, or its sender withdraws it.

use std::time::Instant;

use hf_proto::common::{Id16, PublicKey};
use hf_proto::envelope::header::Head;

use super::{Context, PROGRESS_TIMEOUT, Transfers};
use crate::control;
use crate::parked;
use crate::receive::open_head;
use crate::state;

impl<'a> Transfers<'a> {
    /// Parks transfers past the progress limit, keeping their files; returns how many.
    pub fn expire(&mut self, now: Instant) -> usize {
        let mut paused = 0;
        self.active.retain(|_, t| {
            let expired = now.saturating_duration_since(t.last) >= PROGRESS_TIMEOUT;
            if expired {
                paused += 1;
            }
            !expired
        });
        paused
    }

    /// Whether `bytes` is a `cancel`. When it comes from the sender of the transfer it names, that
    /// transfer and its partial files are deleted.
    pub(super) fn withdraw(&mut self, bytes: &[u8], ctx: &Context<'a>) -> bool {
        let found = control::open_cancel(bytes, ctx.prekeys, &ctx.own, ctx.tokens, state::now());
        let Some((from, tid)) = found else {
            return false;
        };
        let sender = match self.active.get(&tid) {
            Some(t) => Some(t.opener.manifest().sender),
            None => stored_sender(ctx, &tid),
        };
        if sender == Some(from) {
            // Its open partial files close before they are deleted.
            self.active.remove(&tid);
            self.full.remove(&tid);
            ctx.delete_parked(&tid);
        }
        self.withdraw_waiting(ctx, &from, &tid);
        true
    }
}

/// The sender of the parked transfer `tid`.
pub(super) fn stored_sender(ctx: &Context<'_>, tid: &Id16) -> Option<PublicKey> {
    let bytes = parked::read_head(ctx.parked_in(tid), tid).ok()??;
    let head = Head::receive(&bytes).ok()?;
    let opener = open_head(&head, ctx).ok()?;
    (head.header.transfer_id == *tid).then(|| opener.manifest().sender)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::time::Instant;

    use hf_crypto::envelope::{FileMeta, PrekeySecret, Seal, Sealer, TagKey, seal_control};
    use hf_crypto::ids::device_id;
    use hf_crypto::keys::{IdentityKey, Signer};
    use hf_crypto::verify;
    use hf_proto::common::{Ext, Id16, Verified};
    use hf_proto::control::Cancel;
    use hf_proto::identity::prekey::Prekey;

    use crate::parked;
    use crate::partial::PARTIAL_DIR;
    use crate::partial::fixture::{object, unix_now};
    use crate::source::Incoming;
    use crate::transfers::{Context, Outcome, Transfers};

    /// An envelope from `key`, sealed to `to`.
    fn seal<'a>(key: &'a IdentityKey, to: &'a Verified<Prekey>, token: [u8; 16]) -> Seal<'a> {
        let wall = unix_now();
        Seal {
            key,
            to,
            tag_key: TagKey::Token(token),
            created: wall,
            expires: wall + 3600,
        }
    }

    /// The head of a transfer of 4 bytes, and its id.
    fn head_of(seal: Seal<'_>) -> (Id16, Vec<u8>) {
        let meta = FileMeta {
            name: "a.bin".into(),
            size: 4,
            media_type: "application/octet-stream".into(),
            modified: unix_now(),
        };
        let mut sealer = Sealer::files(seal, vec![meta], None).unwrap();
        let tid = sealer.transfer_id();
        let mut sink = |_: u64, _: &[u8]| Ok(());
        sealer.write(b"data", &mut sink).unwrap();
        (tid, sealer.finish(&mut sink).unwrap().head)
    }

    /// The object of a `cancel` of `tid`.
    fn cancel(seal: &Seal<'_>, tid: Id16) -> Incoming {
        let control = Cancel {
            transfer: tid,
            reason: 1,
            ext: Ext::default(),
        };
        let envelope = seal_control(seal, control.encode()).unwrap();
        let id = envelope.manifest.unverified().transfer_id;
        object(id, 0, &envelope.head)
    }

    #[test]
    fn a_cancel_from_a_stranger_is_ignored() {
        let tmp = tempfile::TempDir::new().unwrap();
        let receiver = IdentityKey::generate().unwrap();
        let secret = PrekeySecret::generate();
        let wall = unix_now();
        let prekey = Prekey {
            identity: receiver.public(),
            created: wall - 3600,
            recipient: secret.recipient(),
            ..Prekey::default()
        };
        let to = verify::prekey(receiver.sign(prekey), wall).unwrap();
        let sender = IdentityKey::generate().unwrap();
        // Paired too, but not the one that sent the transfer.
        let stranger = IdentityKey::generate().unwrap();
        let tokens = vec![(sender.public(), [7; 16]), (stranger.public(), [8; 16])];
        let ring = [(wall - 3600, secret)];
        let ctx = Context {
            prekeys: &ring,
            own: device_id(&receiver.public()),
            tokens: &tokens,
            dir: tmp.path(),
            mount: None,
            folders: &[],
            free: &crate::transfers::free,
            guardians: &[],
            people: &[],
            waiting: std::path::Path::new("/nonexistent"),
        };
        let (tid, head) = head_of(seal(&sender, &to, [7; 16]));
        let now = Instant::now();
        let mut active = Transfers::default();
        active.serve(&object(tid, 0, &head), &ctx, now).unwrap();
        // Once while it is in memory, once when it is only on disk.
        let mut restarted = Transfers::default();
        for transfers in [&mut active, &mut restarted] {
            let strange = cancel(&seal(&stranger, &to, [8; 16]), tid);
            let outcome = transfers.serve(&strange, &ctx, now);
            assert!(matches!(outcome, Ok(Outcome::Idle)));
            assert!(parked::exists(ctx.dir, &tid));
        }
        assert!(active.is_active(&tid));
        let real = cancel(&seal(&sender, &to, [7; 16]), tid);
        restarted.serve(&real, &ctx, now).unwrap();
        assert!(!parked::exists(ctx.dir, &tid));
        assert!(!ctx.dir.join(PARTIAL_DIR).exists());
        active.serve(&real, &ctx, now).unwrap();
        assert!(!active.is_active(&tid));
    }
}

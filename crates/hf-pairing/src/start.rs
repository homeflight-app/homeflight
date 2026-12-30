//! Starting a session: the inviter's QR code, link or code, taking an invite up again, and the joiner's
//! scanned, opened or typed input (wire.md §9.2, §9.3).

use hf_crypto::random;
use hf_proto::pairing::{Grant, Invite, PairCode, Role};

use crate::session::{PairingSession, Pending, internal};
use crate::{Error, Join, Local, Reason, Relation, Rendezvous, Step, UsedInvites};

/// An invite in a QR code lives 10 minutes, in a link 24 hours (§9.2 rule 4).
const QR_LIFE: u64 = 600;
const LINK_LIFE: u64 = 86_400;

/// A code for the nameplate the relay allocated (§9.3 rule 1): the 3 digits, then 6 random ones.
///
/// # Errors
/// `BadRequest` when the nameplate is not 3 digits; `Internal` when the generator fails.
pub fn new_code(nameplate: &str) -> Result<PairCode, Error> {
    // 4294 * 10^6 is the largest multiple of 10^6 below 2^32: rejecting above it keeps the digits uniform.
    let n = loop {
        let n = u32::from_be_bytes(random::bytes()?);
        if n < 4_294_000_000 {
            break n % 1_000_000;
        }
    };
    if nameplate.len() != 3 {
        return Err(Error::BadRequest);
    }
    PairCode::parse(&format!("{nameplate}{n:06}"))
}

impl PairingSession {
    /// Invites one of the user's own devices, by QR code or code. A QR invite is [`Self::invite`].
    ///
    /// # Errors
    /// `Internal` when no key can be drawn.
    pub fn invite_own(local: Local, by: Rendezvous, now: u64) -> Result<(Self, Step), Reason> {
        Self::invite(local, Relation::Own, by, None, now)
    }

    /// Invites a person, by link or code; with a `grant` the link is a folder invite (kind 3).
    ///
    /// # Errors
    /// `BadInput` for a grant with a code; `Internal` when no key can be drawn.
    pub fn invite_person(
        local: Local,
        by: Rendezvous,
        grant: Option<Grant>,
        now: u64,
    ) -> Result<(Self, Step), Reason> {
        Self::invite(local, Relation::Person, by, grant, now)
    }

    fn invite(
        local: Local,
        relation: Relation,
        by: Rendezvous,
        grant: Option<Grant>,
        now: u64,
    ) -> Result<(Self, Step), Reason> {
        let (pending, invite) = match by {
            Rendezvous::Code(code) if grant.is_none() => (Pending::Code(code), None),
            Rendezvous::Code(_) => return Err(Reason::BadInput),
            Rendezvous::Invite { relay } => {
                let (kind, life) = match (relation, &grant) {
                    (Relation::Own, _) => (1, QR_LIFE),
                    (Relation::Person, None) => (2, LINK_LIFE),
                    (Relation::Person, Some(_)) => (3, LINK_LIFE),
                };
                let invite = Invite {
                    relay,
                    nameplate: random::bytes().map_err(internal)?,
                    psk: random::bytes().map_err(internal)?,
                    expires: now.saturating_add(life),
                    kind,
                    ..Invite::default()
                };
                (Pending::Invite(invite.clone()), Some(invite))
            }
        };
        Self::inviter(local, relation, pending, invite, grant, now)
    }

    /// Takes up again an invite this side made, after a restart or a pair-watch wake (§9.2 rule 6).
    ///
    /// # Errors
    /// `InviteUsed` once a session answered its message 1; `InviteExpired`; `BadInput` for a grant that
    /// does not go with the invite's kind; `Internal`.
    pub fn resume(
        local: Local,
        invite: Invite,
        grant: Option<Grant>,
        now: u64,
        used: &impl UsedInvites,
    ) -> Result<(Self, Step), Reason> {
        if now > invite.expires {
            return Err(Reason::InviteExpired);
        }
        if grant.is_some() != (invite.kind == 3) {
            return Err(Reason::BadInput);
        }
        if used.is_used(&invite.nameplate) {
            return Err(Reason::InviteUsed);
        }
        let relation = relation_of(&invite);
        Self::inviter(
            local,
            relation,
            Pending::Invite(invite.clone()),
            Some(invite),
            grant,
            now,
        )
    }

    fn inviter(
        local: Local,
        relation: Relation,
        pending: Pending,
        invite: Option<Invite>,
        grant: Option<Grant>,
        now: u64,
    ) -> Result<(Self, Step), Reason> {
        let mut s = Self::new(local, relation, Role::Inviter, pending, now);
        s.invite = invite;
        s.grant = grant;
        s.relation_id = random::bytes().map_err(internal)?;
        Ok((s, Step::default()))
    }

    /// The invite to show as a QR code or share as a link ([`Invite::to_link`]); none for a code or on the
    /// joiner.
    #[must_use]
    pub fn invite_to_show(&self) -> Option<&Invite> {
        self.invite.as_ref().filter(|_| self.role == Role::Inviter)
    }

    /// Joins with a scanned or opened invite or a typed code. The first message goes out at
    /// [`Self::peer_joined`], with the clock of the step (§9.3 rule 3), and the invite is used only then:
    /// a channel that fails or stays empty leaves it good.
    ///
    /// # Errors
    /// `BadInput`, `InviteExpired`, `InviteUsed`, `ScanFromApp` (§9.2), `Internal`.
    pub fn join(
        local: Local,
        input: Join<'_>,
        now: u64,
        used: &mut impl UsedInvites,
    ) -> Result<(Self, Step), Reason> {
        let (relation, pending, invite) = match input {
            Join::Code { code, relation } => {
                let code = PairCode::parse(code).map_err(|_| Reason::BadInput)?;
                (relation, Pending::Code(code), None)
            }
            Join::Link { link, from_camera } => {
                let invite = Invite::from_link(link).map_err(|_| Reason::BadInput)?;
                if invite.kind == 1 && !from_camera {
                    return Err(Reason::ScanFromApp);
                }
                if now > invite.expires {
                    return Err(Reason::InviteExpired);
                }
                if used.is_used(&invite.nameplate) {
                    return Err(Reason::InviteUsed);
                }
                let relation = relation_of(&invite);
                (relation, Pending::Invite(invite.clone()), Some(invite))
            }
        };
        let mut s = Self::new(local, relation, Role::Joiner, pending, now);
        s.invite = invite;
        Ok((s, Step::default()))
    }

    /// The kind of the invite this session runs on; 0 for a code.
    pub(crate) fn invite_kind(&self) -> u64 {
        self.invite.as_ref().map_or(0, |i| i.kind)
    }
}

/// Kind 1 is an own device; 2 and 3 are a person (§9.2 rule 1).
fn relation_of(invite: &Invite) -> Relation {
    if invite.kind == 1 {
        Relation::Own
    } else {
        Relation::Person
    }
}

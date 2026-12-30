//! Fetching a paired device's current prekey when its stored card's prekey is too old to seal to:
//! the live peer answers the card query with a fresh signed prekey in a
//! [`hf_crypto::prekey_box`] box under the send token it issued to this device.

use std::future::Future;
use std::pin::pin;

use hf_crypto::ids::device_id;
use hf_crypto::{prekey_box, verify};
use hf_proto::common::{Id16, SendToken, Verified};
use hf_proto::identity::prekey::Prekey;
use hf_proto::limits::{CLOCK_SKEW_MANIFEST, PREKEY_AGE_MAX};
use hf_transport_relay::ClientError;

use crate::error::Error;
use crate::peer::Peer;
use crate::pipe;
use crate::service::foreign::PipeTo;
use crate::service::links::Endpoint;
use crate::state::State;

/// How long an envelope gives the receiver to take it.
const VALID: u64 = 24 * 3600;

/// What fetching needs from the relay client: a card query (§8.9).
pub trait CardQuery {
    /// `GET /v1/card/{mailbox}?for={device}` with the peer's send token.
    fn card_query(
        &self,
        mailbox: &Id16,
        send_token: &SendToken,
        device: &Id16,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, ClientError>> + Send;
}

impl CardQuery for PipeTo {
    fn card_query(
        &self,
        mailbox: &Id16,
        send_token: &SendToken,
        device: &Id16,
    ) -> impl Future<Output = Result<Option<Vec<u8>>, ClientError>> + Send {
        PipeTo::card_query(self, mailbox, send_token, device)
    }
}

/// The freshest prekey of `target` for sealing at `now`: `stored` when it lasts at least `VALID` more,
/// or the live peer's answer to a card query about its device (`for`), checked against `stored`'s
/// identity and time.
///
/// # Errors
/// `Usage` when the peer does not answer or answers with a prekey that cannot be used; `Relay` when the
/// card query itself fails.
pub async fn fresh_prekey<C: CardQuery>(
    name: &str,
    target: &pipe::Target,
    stored: &Verified<Prekey>,
    client: Option<&C>,
    now: u64,
) -> Result<Verified<Prekey>, Error> {
    if lasts(stored, now) {
        return Ok(stored.clone());
    }
    let Some(client) = client else {
        return Err(offline(name));
    };
    let about = device_id(&stored.identity);
    let reply = client
        .card_query(&target.mailbox, &target.token, &about)
        .await?;
    let Some(bytes) = reply else {
        return Err(offline(name));
    };
    answered(name, &target.token, stored, &bytes, now)
}

/// Whether an envelope of [`VALID`] can still be sealed to `prekey`.
fn lasts(prekey: &Prekey, now: u64) -> bool {
    prekey.created.saturating_add(PREKEY_AGE_MAX) >= now.saturating_add(VALID)
}

/// The prekey in the box `bytes`, whichever way it came, checked against `stored`'s identity and time.
pub(crate) fn answered(
    name: &str,
    token: &SendToken,
    stored: &Verified<Prekey>,
    bytes: &[u8],
    now: u64,
) -> Result<Verified<Prekey>, Error> {
    let about = device_id(&stored.identity);
    let signed = prekey_box::open(token, &about, bytes).map_err(|_| unusable(name))?;
    let fresh = verify::prekey(signed, now).map_err(|_| unusable(name))?;
    if fresh.identity != stored.identity
        || fresh.created < stored.created
        || fresh.created > now.saturating_add(CLOCK_SKEW_MANIFEST)
        || !lasts(&fresh, now)
    {
        return Err(unusable(name));
    }
    Ok(fresh)
}

/// `held` when it lasts, with nobody asked. Else the first good answer of two asked at once: the peer
/// itself over the direct path, and the way of `relay`, whose error stands when neither brings one.
pub(crate) async fn renewed(
    direct: Option<&Endpoint>,
    state: &State,
    peer: &Peer,
    held: &Verified<Prekey>,
    now: u64,
    relay: impl Future<Output = Result<Verified<Prekey>, Error>>,
) -> Result<Verified<Prekey>, Error> {
    if lasts(held, now) {
        return Ok(held.clone());
    }
    #[cfg(feature = "iroh")]
    let direct = crate::greeting::heard(direct, state, peer, held, now);
    #[cfg(not(feature = "iroh"))]
    let direct = async {
        let _ = (direct, state, peer);
        None
    };
    let (mut direct, mut relay) = (pin!(direct), pin!(relay));
    tokio::select! {
        biased;
        found = &mut direct => match found {
            Some(fresh) => Ok(fresh),
            None => relay.await,
        },
        answer = &mut relay => match answer {
            Ok(fresh) => Ok(fresh),
            Err(error) => direct.await.ok_or(error),
        },
    }
}

fn offline(name: &str) -> Error {
    Error::Usage(format!(
        "{name} has not been online for more than 13 days and is not answering now: run `hf-cli receive` on it, then try again"
    ))
}

fn unusable(name: &str) -> Error {
    Error::Usage(format!("{name} answered with a prekey that cannot be used"))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use std::cell::Cell;

    use hf_crypto::envelope::PrekeySecret;
    use hf_crypto::keys::{IdentityKey, Signer};
    use hf_proto::identity::prekey::SignedPrekey;

    use super::*;

    const NOW: u64 = 1_700_000_000;
    const DAY: u64 = 24 * 3600;
    const TOKEN: SendToken = [7; 16];

    struct Fake {
        about: Id16,
        reply: Option<Vec<u8>>,
        calls: Cell<usize>,
    }

    impl CardQuery for Fake {
        fn card_query(
            &self,
            _mailbox: &Id16,
            _send_token: &SendToken,
            device: &Id16,
        ) -> impl Future<Output = Result<Option<Vec<u8>>, ClientError>> + Send {
            assert_eq!(*device, self.about, "`for` is the device asked about");
            self.calls.set(self.calls.get() + 1);
            let reply = self.reply.clone();
            async move { Ok(reply) }
        }
    }

    fn signed(key: &IdentityKey, created: u64) -> SignedPrekey {
        key.sign(Prekey {
            identity: key.public(),
            created,
            recipient: PrekeySecret::generate().recipient(),
            ..Prekey::default()
        })
    }

    fn stored(key: &IdentityKey, created: u64) -> Verified<Prekey> {
        verify::prekey(signed(key, created), NOW).unwrap()
    }

    fn target() -> pipe::Target {
        pipe::Target {
            mailbox: [1; 16],
            token: TOKEN,
            identity: [2; 32],
            origin: String::new(),
        }
    }

    /// A peer asked about the device of `key`, answering with `signed`.
    fn answer(key: &IdentityKey, signed: &SignedPrekey) -> Fake {
        let about = device_id(&key.public());
        Fake {
            about,
            reply: Some(prekey_box::seal(&TOKEN, &about, signed).unwrap()),
            calls: Cell::new(0),
        }
    }

    #[tokio::test]
    async fn fresh_enough_is_not_fetched() {
        let key = IdentityKey::generate().unwrap();
        let stored = stored(&key, NOW - 12 * DAY);
        let client = Fake {
            about: [0; 16],
            reply: None,
            calls: Cell::new(0),
        };
        let fresh = fresh_prekey("b", &target(), &stored, Some(&client), NOW)
            .await
            .unwrap();
        assert_eq!(
            client.calls.get(),
            0,
            "a fresh stored prekey is not fetched"
        );
        assert_eq!(fresh.created, stored.created);
    }

    #[tokio::test]
    async fn prekey_of_another_identity_is_refused() {
        let mine = IdentityKey::generate().unwrap();
        let other = IdentityKey::generate().unwrap();
        let stored = stored(&mine, NOW - 30 * DAY);
        let client = answer(&mine, &signed(&other, NOW));
        let err = fresh_prekey("b", &target(), &stored, Some(&client), NOW)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be used"), "{err}");
    }

    #[tokio::test]
    async fn a_prekey_signed_by_the_guardian_instead_of_the_phone_is_refused() {
        let phone = IdentityKey::generate().unwrap();
        let guardian = IdentityKey::generate().unwrap();
        let stored = stored(&phone, NOW - 30 * DAY);
        let client = answer(&phone, &signed(&guardian, NOW));
        let found = fresh_prekey("b", &target(), &stored, Some(&client), NOW).await;
        assert!(found.is_err());
    }

    #[tokio::test]
    async fn older_prekey_is_refused() {
        let key = IdentityKey::generate().unwrap();
        let old = stored(&key, NOW - 30 * DAY);
        let client = answer(&key, &signed(&key, old.created - 1));
        let err = fresh_prekey("b", &target(), &old, Some(&client), NOW)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be used"), "{err}");
    }

    #[tokio::test]
    async fn prekey_from_the_future_is_refused() {
        let key = IdentityKey::generate().unwrap();
        let stored = stored(&key, NOW - 30 * DAY);
        let future = NOW + CLOCK_SKEW_MANIFEST + 1;
        let client = answer(&key, &signed(&key, future));
        let err = fresh_prekey("b", &target(), &stored, Some(&client), NOW)
            .await
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be used"), "{err}");
    }
}

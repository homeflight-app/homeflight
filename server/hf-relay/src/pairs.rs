//! The rendezvous channels of pairing (§9.3) in RAM. A channel holds exactly two participants, relays the
//! frames of one to the other and is burned when a session with two participants ends. It never looks inside
//! a message.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use hf_proto::Error;
use hf_proto::pairing::PairRelayFrame;
use tokio::sync::mpsc;

/// Frames queued for one participant; with 65 KiB each this is the RAM a channel may hold per side.
const QUEUE: usize = 2;

#[derive(Default)]
struct Entry {
    /// Tells this channel from a later one on the same nameplate, so a late seat never touches it.
    id: u64,
    slots: [Option<mpsc::Sender<PairRelayFrame>>; 2],
    /// Participants that ever connected.
    joined: u8,
    burned: bool,
    /// When the entry is forgotten, relay clock.
    expires: u64,
}

/// One participant's place in a channel. Dropping it leaves the channel.
pub struct Seat {
    pairs: Arc<Pairs>,
    nameplate: String,
    id: u64,
    side: usize,
    /// Frames from the relay and the peer.
    pub inbox: mpsc::Receiver<PairRelayFrame>,
    /// Whether the participant was the second to connect.
    pub second: bool,
}

impl Seat {
    /// The queue of the other participant, if it is still there.
    #[must_use]
    pub fn peer(&self) -> Option<mpsc::Sender<PairRelayFrame>> {
        self.pairs.peer(&self.nameplate, self.id, self.side)
    }

    /// The nameplate.
    #[must_use]
    pub fn nameplate(&self) -> &str {
        &self.nameplate
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.pairs.leave(&self.nameplate, self.id, self.side);
    }
}

/// All the channels.
pub struct Pairs {
    cap: usize,
    entries: Mutex<HashMap<String, Entry>>,
    next: AtomicU64,
}

impl Pairs {
    /// A table of at most `cap` code channels and `cap` invite channels, burned ones included: a flood of one
    /// kind never stops the other.
    #[must_use]
    pub fn new(cap: usize) -> Pairs {
        Pairs {
            cap,
            entries: Mutex::default(),
            next: AtomicU64::new(1),
        }
    }

    fn full(&self, map: &HashMap<String, Entry>, code: bool) -> bool {
        map.keys().filter(|n| (n.len() == 3) == code).count() >= self.cap
    }

    fn entries(&self) -> MutexGuard<'_, HashMap<String, Entry>> {
        crate::lock(&self.entries)
    }

    /// Allocates a free 3-digit nameplate and seats its first participant (§9.3 rule 1).
    ///
    /// # Errors
    /// `RateLimited` when none is free or the table is full.
    pub fn allocate(self: &Arc<Self>, now: u64, life: u64) -> Result<Seat, Error> {
        let mut map = self.entries();
        sweep(&mut map, now);
        if self.full(&map, true) {
            return Err(Error::RateLimited);
        }
        let start =
            u16::from_be_bytes(hf_crypto::random::bytes().map_err(|_| Error::Internal)?) % 1000;
        let free = (0..1000u16)
            .map(|i| format!("{:03}", (start + i) % 1000))
            .find(|n| !map.contains_key(n))
            .ok_or(Error::RateLimited)?;
        Ok(self.seat(&mut map, &free, 0, now + life))
    }

    /// Whether a code channel `nameplate` exists and still has a free second seat.
    #[must_use]
    pub fn code_open(&self, nameplate: &str, now: u64) -> bool {
        let mut map = self.entries();
        sweep(&mut map, now);
        map.get(nameplate)
            .is_some_and(|e| !e.burned && e.slots[1].is_none() && e.joined < 2)
    }

    /// Seats a participant of `nameplate`. A code's channel must exist (`create` false); an invite's is made
    /// by its first participant.
    ///
    /// # Errors
    /// `NotFound` for a code nobody allocated, `NameplateUsed` for a channel with two participants or burned,
    /// `RateLimited` when the table is full.
    pub fn join(
        self: &Arc<Self>,
        nameplate: &str,
        create: bool,
        now: u64,
        life: u64,
    ) -> Result<Seat, Error> {
        let mut map = self.entries();
        sweep(&mut map, now);
        let Some(entry) = map.get_mut(nameplate) else {
            if !create {
                return Err(Error::NotFound);
            }
            if self.full(&map, false) {
                return Err(Error::RateLimited);
            }
            return Ok(self.seat(&mut map, nameplate, 0, now + life));
        };
        if entry.burned || entry.slots[1].is_some() || entry.joined >= 2 {
            return Err(Error::NameplateUsed);
        }
        entry.joined = 2;
        entry.expires = now + life;
        let seat = self.seat_in(entry, nameplate, 1);
        // Both sides hear that the other is there (§9.3 rule 3).
        for tx in entry.slots.iter().flatten() {
            _ = tx.try_send(PairRelayFrame::PeerJoined(hf_proto::common::Ext::default()));
        }
        Ok(seat)
    }

    fn seat(
        self: &Arc<Self>,
        map: &mut HashMap<String, Entry>,
        nameplate: &str,
        side: usize,
        expires: u64,
    ) -> Seat {
        let entry = map.entry(nameplate.to_owned()).or_default();
        entry.id = self.next.fetch_add(1, Ordering::Relaxed);
        entry.joined = 1;
        entry.expires = expires;
        self.seat_in(entry, nameplate, side)
    }

    fn seat_in(self: &Arc<Self>, entry: &mut Entry, nameplate: &str, side: usize) -> Seat {
        let (tx, inbox) = mpsc::channel(QUEUE);
        entry.slots[side] = Some(tx);
        Seat {
            pairs: self.clone(),
            nameplate: nameplate.to_owned(),
            id: entry.id,
            side,
            inbox,
            second: side == 1,
        }
    }

    fn peer(&self, nameplate: &str, id: u64, side: usize) -> Option<mpsc::Sender<PairRelayFrame>> {
        let map = self.entries();
        let entry = map.get(nameplate).filter(|e| e.id == id)?;
        entry.slots[1 - side].clone()
    }

    /// A participant left: the other loses its peer; a channel that never had two goes away, one that had
    /// stays burned until it expires (§9.3 rule 3).
    fn leave(&self, nameplate: &str, id: u64, side: usize) {
        let mut map = self.entries();
        let Some(entry) = map.get_mut(nameplate).filter(|e| e.id == id) else {
            return;
        };
        entry.slots[side] = None;
        if entry.joined >= 2 {
            entry.burned = true;
            entry.slots[1 - side] = None;
        } else {
            map.remove(nameplate);
        }
    }

    /// Forgets the channels that expired.
    pub fn sweep(&self, now: u64) {
        let mut map = self.entries();
        sweep(&mut map, now);
        map.shrink_to_fit();
    }

    /// Channels held, burned ones included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries().len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn sweep(map: &mut HashMap<String, Entry>, now: u64) {
    map.retain(|_, e| e.expires > now);
}

//! The questions for what an answer left out: few, and by the clock.

use std::str::FromStr;
use std::time::Instant;

use hickory_proto::op::{Message, MessageType, OpCode, Query};
use hickory_proto::rr::{DNSClass, Name, RecordType};

use super::{ASK_AGAIN, Records, SERVICE};

const MAX_QUESTIONS: usize = 8;
const TRIES: u8 = 3;

/// The questions asked for one missing thing.
#[derive(Clone, Copy, Default)]
pub(super) struct Asked {
    times: u8,
    at: Option<Instant>,
}

impl Asked {
    pub(super) fn due(&self) -> bool {
        self.times < TRIES
    }

    pub(super) fn note(&mut self, now: Instant) {
        self.times += 1;
        self.at = Some(now);
    }

    pub(super) fn revive(&mut self, now: Instant) {
        if self.at.is_some_and(|at| at + ASK_AGAIN <= now) {
            *self = Asked::default();
        }
    }
}

impl Records {
    /// One query for what is still missing, each thing a few times only; `None` when nothing is.
    pub(crate) fn ask(&mut self, now: Instant) -> Option<Vec<u8>> {
        let mut message = Message::new(0, MessageType::Query, OpCode::Query);
        let mut add = |name: Name, kind: RecordType| {
            message.add_query(question(name, kind));
        };
        let mut left = MAX_QUESTIONS;
        for (label, instance) in &mut self.instances {
            if instance.srv.is_empty()
                && instance.asked.due()
                && left > 0
                && let Ok(name) = Name::from_str(&format!("{label}.{SERVICE}"))
            {
                instance.asked.note(now);
                left -= 1;
                add(name, RecordType::SRV);
            }
            for srv in &mut instance.srv {
                if !self.hosts.contains_key(&srv.host) && srv.asked.due() && left > 1 {
                    srv.asked.note(now);
                    left -= 2;
                    add(srv.host.clone(), RecordType::A);
                    add(srv.host.clone(), RecordType::AAAA);
                }
            }
        }
        (left < MAX_QUESTIONS)
            .then(|| message.to_vec().ok())
            .flatten()
    }
}

fn question(name: Name, kind: RecordType) -> Query {
    let mut query = Query::query(name, kind);
    query.set_query_class(DNSClass::IN);
    query
}

/// The question a new ear asks at once, so that a restart does not forget the peers for long.
pub(crate) fn hello() -> Option<Vec<u8>> {
    let mut message = Message::new(0, MessageType::Query, OpCode::Query);
    message.add_query(question(Name::from_str(SERVICE).ok()?, RecordType::PTR));
    message.to_vec().ok()
}

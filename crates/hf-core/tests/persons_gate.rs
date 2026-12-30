//! People, end to end: María has a phone and a PC of her own, Ana has a phone. María's phone invited
//! Ana, shared her with the PC and told her that the PC holds for it. One function per row, (a) and on.
#![cfg(feature = "iroh")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;
// Not all of it is used here.
#[path = "common/sleeper.rs"]
mod sleeper;

use std::fs;
use std::time::Duration;

use common::push::{Asleep, open, state};
use common::{CHILD, Steps, delivered, run_child, spools, state_of, until};
use hf_core::api::{Core, DestinationKind, Event, FileSource, Platform};
use hf_core::state::{PairKind, State};
use hf_delivery::{Block, SendState, WaitReason};
use sleeper::{Sleeper, eventually, invite};

struct Gate {
    /// María's phone and PC.
    maria: Asleep,
    ana: Core,
    ana_steps: Steps,
}

impl Gate {
    /// All three run, Ana is paired with María's phone and was told of the PC.
    async fn new() -> Gate {
        let mut maria = Asleep::new(1).await;
        let home = maria.homes.path().join("ana");
        let url = state(&maria.pc_home()).relay.unwrap().url;
        let (ana, mut ana_steps) = open(&home, Platform::Android, &url).await;
        ana.set_name("ana").await.unwrap();
        maria.phone.set_name("maria").await.unwrap();
        ana.start().await;
        maria.phone.start().await;
        invite(&mut maria, &ana, &mut ana_steps).await;
        let gate = Gate {
            maria,
            ana,
            ana_steps,
        };
        eventually("Ana is not told of the PC", || {
            !gate.anas().devices[0].guardians.is_empty()
        })
        .await;
        gate
    }

    fn anas(&self) -> State {
        state(&self.maria.homes.path().join("ana"))
    }

    /// Where María's phone finds Ana.
    fn to_ana(&self) -> String {
        let mut all = self.maria.phone.destinations().into_iter();
        let ana = all.find(|d| d.kind == DestinationKind::Person);
        ana.expect("Ana is a destination").id
    }

    /// Where Ana finds María.
    fn to_maria(&self) -> String {
        self.ana.destinations().remove(0).id
    }

    fn files(&self, names: &[&str]) -> Vec<FileSource> {
        let write = |name: &&str| {
            let path = self.maria.homes.path().join(name);
            fs::write(&path, name).unwrap();
            FileSource::Path(path)
        };
        names.iter().map(write).collect()
    }

    async fn ana_sends(&self, names: &[&str]) -> String {
        let files = self.files(names);
        self.ana.send_files(&self.to_maria(), files).await.unwrap()
    }

    async fn maria_sends(&self, name: &str) -> String {
        let (to, files) = (self.to_ana(), self.files(&[name]));
        self.maria.phone.send_files(&to, files).await.unwrap()
    }

    /// Whether `name` landed in the directory the home `of` keeps for the other person.
    fn landed(&self, of: &str, name: &str) -> bool {
        let home = self.maria.homes.path().join(of);
        let devices = state(&home).devices;
        let person = devices.iter().find(|d| d.kind == PairKind::Person);
        let dir = &person.expect("a person").inbox_dir;
        assert!(!dir.is_empty());
        let file = home.join("inbox").join(dir).join(name);
        fs::read_to_string(file).is_ok_and(|held| held == name)
    }
}

/// Waits until the forecast of `core` for `to` leads with `key`.
async fn says(core: &Core, to: &str, key: &str) {
    let asked = async {
        loop {
            let forecast = core.forecast(to, 9).await.unwrap();
            if forecast.phrases[0].key == key {
                assert!(!forecast.blocked);
                return;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    };
    let asked = tokio::time::timeout(Duration::from_secs(40), asked).await;
    asked.unwrap_or_else(|_| panic!("no {key}"));
}

fn first_sends(steps: &mut Steps) -> usize {
    let events = steps.waiting().into_iter();
    events
        .filter(|e| matches!(e, Event::FirstSend { .. }))
        .count()
}

/// (a) This first send does not wait: María invited Ana, and whom one invites needs no question (§3.5). The wait for a first send is in row (b), at Ana's end.
async fn a_ana_sends_three_files(g: &mut Gate) {
    let names = ["one", "two", "three"];
    let id = g.ana_sends(&names).await;
    until(&g.ana, &id, delivered).await;
    for name in names {
        assert!(g.landed("phone", name), "{name}");
    }
    assert_eq!(first_sends(&mut g.maria.phone_steps), 0);
}

/// (b) Ana did not invite, so María's first send waits for Ana's yes; the next goes at once.
async fn b_maria_sends_to_ana_online(g: &mut Gate) {
    let id = g.maria_sends("hello").await;
    let asked = loop {
        if let Event::FirstSend { id, .. } = g.ana_steps.event().await {
            break id;
        }
    };
    assert_eq!(asked, id);
    assert!(!g.landed("ana", "hello"));
    g.ana.accept_first(&id, true).await.unwrap();
    until(&g.maria.phone, &id, delivered).await;
    assert!(g.landed("ana", "hello"));
    says(&g.maria.phone, &g.to_ana(), "plan.now").await;
    let next = g.maria_sends("again").await;
    until(&g.maria.phone, &next, delivered).await;
    assert_eq!(first_sends(&mut g.ana_steps), 0);
}

/// (c) Ana has no PC: it waits in María's phone until Ana opens Homeflight.
async fn c_anas_phone_is_off(g: &mut Gate) {
    g.ana.stop().await;
    says(&g.maria.phone, &g.to_ana(), "plan.when_opens").await;
    let id = g.maria_sends("later").await;
    let waits = |s: &SendState| {
        let waiting = [WaitReason::DeviceOn, WaitReason::OpensApp];
        matches!(s, SendState::Waiting(why) if waiting.contains(why))
    };
    until(&g.maria.phone, &id, waits).await;
    g.ana.start().await;
    until(&g.maria.phone, &id, delivered).await;
    assert!(g.landed("ana", "later"));
}

/// (d) Run before (b): until Ana takes María's sends she holds no wake token, so the plan is the PC
/// and not a wake.
async fn d_marias_phone_is_off(g: &mut Gate) {
    g.maria.phone.stop().await;
    says(&g.ana, &g.to_maria(), "plan.held_by_their_pc").await;
    let id = g.ana_sends(&["held"]).await;
    until(&g.ana, &id, |s| matches!(s, SendState::HeldBy(_))).await;
    let held = g.maria.pc_home().join("held").join(&id);
    assert!(held.exists());
    // From here on only the PC has it to give.
    g.ana.stop().await;
    g.maria.phone.start().await;
    eventually("did not arrive", || g.landed("phone", "held")).await;
    eventually("still held", || !held.exists()).await;
    g.ana.start().await;
    until(&g.ana, &id, delivered).await;
}

/// (f) María removes Ana: Ana is told, and nothing more is sealed for María.
async fn f_maria_removes_ana(g: &mut Gate) {
    let to = g.to_maria();
    g.maria.phone.remove_destination(&g.to_ana()).await.unwrap();
    eventually("Ana is not told", || g.anas().devices[0].ended_by_peer).await;
    let forecast = g.ana.forecast(&to, 9).await.unwrap();
    assert!(forecast.blocked);
    assert_eq!(forecast.phrases[0].key, "plan.blocked_revoked");
    let home = g.maria.homes.path().join("ana");
    let (spooled, listed) = (spools(&home), g.ana.transfers().len());
    let sent = g.ana.send_files(&to, g.files(&["refused"])).await;
    assert!(
        matches!(sent, Err(hf_core::Error::Blocked(Block::Revoked))),
        "{sent:?}"
    );
    assert_eq!((spools(&home), g.ana.transfers().len()), (spooled, listed));
}

async fn six_rows() {
    let mut g = Gate::new().await;
    a_ana_sends_three_files(&mut g).await;
    d_marias_phone_is_off(&mut g).await;
    b_maria_sends_to_ana_online(&mut g).await;
    c_anas_phone_is_off(&mut g).await;
    f_maria_removes_ana(&mut g).await;
    g.ana.stop().await;
    g.maria.phone.stop().await;
    g.maria.pc.stop().await;
}

/// Runs `test` in a process of its own with short waits.
fn child(name: &str, test: impl Future<Output = ()>) {
    if std::env::var(CHILD).is_err() {
        let envs = [
            (CHILD, "1"),
            ("HF_TEST_QUEUE_SECS", "1"),
            ("HF_TEST_GATE_SECS", "1"),
            ("HF_TEST_STALL_SECS", "15"),
        ];
        return run_child(name, &envs);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(test);
}

#[test]
fn the_six_rows_with_a_person() {
    child("the_six_rows_with_a_person", six_rows());
}

/// (e) María's phone removes María's PC: Ana gets `token-rotate`, her old token is refused and her
/// next send works.
#[test]
fn removing_the_pc_rotates_anas_token() {
    child("removing_the_pc_rotates_anas_token", async {
        let t = Sleeper::new().await;
        let old = t.asker();
        t.asleep.phone.start().await;
        let before = t.phone_entry().token;
        let pc = hex::encode(t.pc_identity());
        t.asleep.phone.remove_destination(&pc).await.unwrap();
        eventually("no token-rotate", || t.phone_entry().token != before).await;
        // The PC still runs and knows only the old token; the phone takes it no more.
        let new = hex::decode(t.phone_entry().token).unwrap();
        let entry = state(&t.asleep.homes.path().join("phone"));
        let ana = entry.devices.iter().find(|d| d.kind == PairKind::Person);
        assert_eq!(hex::decode(&ana.unwrap().issued).unwrap(), new);
        let mailbox = phones_mailbox(&t);
        // From the moment her answer with the new one arrives.
        let refused = async {
            while !matches!(old.relay.presence(&mailbox, &old.token).await, Ok(None)) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let refused = tokio::time::timeout(Duration::from_secs(20), refused).await;
        assert!(refused.is_ok(), "the old token is still served");
        let file = t.asleep.homes.path().join("after");
        fs::write(&file, "after").unwrap();
        let to = hex::encode(t.phone_identity());
        let files = vec![FileSource::Path(file)];
        let id = t.person.send_files(&to, files).await.unwrap();
        until(&t.person, &id, delivered).await;
        assert!(matches!(state_of(&t.person, &id), SendState::Delivered(_)));
    });
}

fn phones_mailbox(t: &Sleeper) -> hf_proto::common::Id16 {
    let card = hex::decode(t.phone_entry().card).unwrap();
    let card = hf_proto::identity::card::SignedCard::decode(&card).unwrap();
    card.unverified().relays[0].mailbox
}

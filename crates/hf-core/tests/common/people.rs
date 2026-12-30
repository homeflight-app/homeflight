//! Two homes of two people, and what their states say of each other.

use std::path::Path;
use std::sync::Arc;

use hf_core::api::{Core, InviteBy, PairStart, PairingStep};
use hf_core::state::{Device, FileStore, PairKind, State, Store};
use hf_core::vault::FileVault;
use tempfile::TempDir;

use super::{Restartable, Steps, device};

pub struct People {
    pub a: Core,
    pub b: Core,
    pub a_steps: Steps,
    pub b_steps: Steps,
    pub homes: TempDir,
    /// Keeps the relay alive.
    pub server: Restartable,
}

/// Homes `a` and `b`, not paired.
pub async fn strangers() -> People {
    strangers_on(Restartable::start()).await
}

/// [`strangers`] through `server`.
pub async fn strangers_on(server: Restartable) -> People {
    let homes = TempDir::new().unwrap();
    let (a, a_steps) = device(&homes.path().join("a"), "a", &server.url).await;
    let (b, b_steps) = device(&homes.path().join("b"), "b", &server.url).await;
    People {
        a,
        b,
        a_steps,
        b_steps,
        homes,
        server,
    }
}

/// Homes `a` and `b`, `b` having opened the link `a` sent.
pub async fn people() -> People {
    let mut t = strangers().await;
    let start = PairStart::InvitePerson {
        by: InviteBy::Link,
        folder: None,
        name_hint: "b".into(),
    };
    let (a_id, link) = t.shown(start).await;
    let scanned = false;
    let join = PairStart::JoinLink { link, scanned };
    let ends = t.end(a_id, join, true).await;
    let paired = |name: &str| PairingStep::Paired { name: name.into() };
    assert_eq!(ends, (paired("b"), paired("a")));
    t
}

impl People {
    /// What `a` shows when it starts a pairing with `start`, and the pairing's id.
    pub async fn shown(&mut self, start: PairStart) -> (String, String) {
        let id = self.a.pair_start(start).await.unwrap();
        match self.a_steps.next().await {
            PairingStep::ShowLink(shown) | PairingStep::ShowCode(shown) => (id, shown),
            step => panic!("nothing to show: {step:?}"),
        }
    }

    /// `b` joins with `join` and both users say yes, asked about a `person` or not: how it ends for each.
    pub async fn end(
        &mut self,
        a_id: String,
        join: PairStart,
        person: bool,
    ) -> (PairingStep, PairingStep) {
        let b_id = self.b.pair_start(join).await.unwrap();
        let sides = [
            (&self.a, a_id, &mut self.a_steps),
            (&self.b, b_id, &mut self.b_steps),
        ];
        for (core, id, steps) in sides {
            let step = steps.next().await;
            let PairingStep::Emojis { person: asked, .. } = &step else {
                panic!("no emojis: {step:?}");
            };
            assert_eq!(*asked, person);
            core.pair_confirm(&id, true);
        }
        (self.a_steps.next().await, self.b_steps.next().await)
    }

    /// `b` joins a new invitation of `a`, and both say yes.
    pub async fn pair_again(&mut self) {
        self.pair_again_as("b").await;
    }

    /// [`People::pair_again`], `a` having typed `name`.
    pub async fn pair_again_as(&mut self, name: &str) {
        self.a_steps.waiting();
        self.b_steps.waiting();
        let start = PairStart::InvitePerson {
            by: InviteBy::Link,
            folder: None,
            name_hint: name.into(),
        };
        let (a_id, link) = self.shown(start).await;
        let scanned = false;
        let join = PairStart::JoinLink { link, scanned };
        let ends = self.end(a_id, join, true).await;
        let paired = |step: &PairingStep| matches!(step, PairingStep::Paired { .. });
        assert!(paired(&ends.0) && paired(&ends.1), "{ends:?}");
    }

    pub fn state(&self, name: &str) -> State {
        store(&self.homes.path().join(name)).load().unwrap()
    }

    /// The one device `name` is paired with.
    pub fn peer(&self, name: &str) -> Device {
        let mut devices = self.state(name).devices;
        assert_eq!(devices.len(), 1);
        devices.remove(0)
    }
}

pub fn store(home: &Path) -> FileStore {
    let vault = Arc::new(FileVault::new(home.join("master.key")));
    FileStore::new(home.to_owned(), vault)
}

/// Makes the home `of` take the device named `who` for a person's, or for its own.
pub fn take_for(of: &Path, who: &str, kind: PairKind) {
    let store = store(of);
    let mut state = store.load().unwrap();
    let device = state.devices.iter_mut().find(|d| d.name == who).unwrap();
    device.kind = kind;
    store.save(&state).unwrap();
}

/// [`take_for`] in a home whose core runs.
pub async fn take_for_running(core: &Core, who: &str, kind: PairKind) {
    let edit = core.edit_state(|state| {
        let device = state.devices.iter_mut().find(|d| d.name == who).unwrap();
        device.kind = kind;
    });
    edit.await.unwrap();
}

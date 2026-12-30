//! Three cores, each paired with the other two through one relay.

use hf_core::api::{Core, PairingStep};
use tempfile::TempDir;

use super::{Restartable, Steps, device, join_by_code};

pub struct Trio {
    pub a: Core,
    pub b: Core,
    pub c: Core,
    pub homes: TempDir,
    /// What `a` tells, to pair it with one more.
    pub a_steps: Steps,
    /// Keeps the relay alive.
    pub server: Restartable,
}

async fn pair(a: &Core, a_steps: &mut Steps, b: &Core, b_steps: &mut Steps) {
    let (a_id, b_id) = join_by_code(a, a_steps, b).await;
    for (core, id, steps) in [(a, a_id, &mut *a_steps), (b, b_id, &mut *b_steps)] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Emojis { .. }), "{step:?}");
        core.pair_confirm(&id, true);
    }
    for steps in [a_steps, b_steps] {
        let step = steps.next().await;
        assert!(matches!(step, PairingStep::Paired { .. }), "{step:?}");
    }
}

/// Homes `a`, `b` and `c`, all paired.
pub async fn trio() -> Trio {
    three(true).await
}

/// [`trio`] with `b` and `c` paired only with `a`: they do not know each other.
#[allow(dead_code)]
pub async fn trio_apart() -> Trio {
    three(false).await
}

async fn three(all: bool) -> Trio {
    let server = Restartable::start();
    let homes = TempDir::new().unwrap();
    let (a, mut a_steps) = device(&homes.path().join("a"), "a", &server.url).await;
    let (b, mut b_steps) = device(&homes.path().join("b"), "b", &server.url).await;
    let (c, mut c_steps) = device(&homes.path().join("c"), "c", &server.url).await;
    pair(&a, &mut a_steps, &b, &mut b_steps).await;
    pair(&a, &mut a_steps, &c, &mut c_steps).await;
    if all {
        pair(&b, &mut b_steps, &c, &mut c_steps).await;
    }
    Trio {
        a,
        b,
        c,
        homes,
        a_steps,
        server,
    }
}

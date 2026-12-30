use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use tokio::time::sleep;

use super::*;
use crate::card::tests::state_at;
use crate::state::{Device, State, node_key};
use hf_crypto::keys::Signer;

/// One peer that is heard, what was heard of it, and the dials to it: `under` way, the `most` at once and
/// when each began.
#[derive(Default)]
struct World {
    heard: Mutex<Option<u32>>,
    under: AtomicU32,
    most: AtomicU32,
    /// Whether the dials connect.
    answers: AtomicBool,
    at: Mutex<Vec<Instant>>,
}

struct Under(Arc<World>);

impl Drop for Under {
    fn drop(&mut self) {
        self.0.under.fetch_sub(1, Relaxed);
    }
}

impl World {
    fn dials(&self) -> usize {
        self.at.lock().unwrap().len()
    }

    /// The waits between a dial and the next, in seconds.
    fn waits(&self) -> Vec<u64> {
        let at = self.at.lock().unwrap();
        at.windows(2).map(|w| (w[1] - w[0]).as_secs()).collect()
    }
}

/// [`keep`] running over a peer that is heard and whose dials last `lasts`.
fn running(
    relay: Option<watch::Receiver<ConnectionState>>,
    lasts: Duration,
) -> (Arc<World>, JoinSet<()>) {
    let world = Arc::new(World::default());
    *world.heard.lock().unwrap() = Some(0);
    let (seen, dialled) = (Arc::clone(&world), Arc::clone(&world));
    let heard = move || {
        let heard = *seen.heard.lock().unwrap();
        async move { heard.map(|h| ("peer", h)).into_iter().collect() }
    };
    let dial = move |_| {
        let world = Arc::clone(&dialled);
        async move {
            world.at.lock().unwrap().push(Instant::now());
            let under = world.under.fetch_add(1, Relaxed) + 1;
            let _under = Under(Arc::clone(&world));
            world.most.fetch_max(under, Relaxed);
            sleep(lasts).await;
            world.answers.load(Relaxed)
        }
    };
    let mut task = JoinSet::new();
    task.spawn(async move { keep(relay, heard, dial).await });
    (world, task)
}

const HOUR: Duration = Duration::from_hours(1);

#[tokio::test(start_paused = true)]
async fn nobody_is_dialled_while_the_relay_is_connected() {
    let (relay, state) = watch::channel(ConnectionState::Up);
    let (world, _task) = running(Some(state), HOUR);
    sleep(HOUR).await;
    assert_eq!(world.dials(), 0);
    relay.send_replace(ConnectionState::Down);
    sleep(Duration::from_secs(3)).await;
    assert_eq!((world.dials(), world.under.load(Relaxed)), (1, 1));
    // One under way is cut at once.
    relay.send_replace(ConnectionState::Up);
    sleep(Duration::from_millis(1)).await;
    assert_eq!(world.under.load(Relaxed), 0);
    sleep(HOUR).await;
    assert_eq!(world.dials(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_does_not_answer_is_dialled_less_and_less() {
    let (world, _task) = running(None, HOUR);
    sleep(Duration::from_mins(10)).await;
    assert_eq!(world.most.load(Relaxed), 1);
    let waits = world.waits();
    assert_eq!(waits[..6], [12, 14, 18, 26, 42, 70], "{waits:?}");
    assert!(waits[5..].iter().all(|w| *w == 70), "{waits:?}");
    // Heard anew.
    *world.heard.lock().unwrap() = Some(1);
    let before = world.dials();
    sleep(Duration::from_secs(30)).await;
    assert!(world.dials() >= before + 2);
}

#[tokio::test(start_paused = true)]
async fn a_peer_said_to_come_and_go_is_not_dialled_more() {
    let (world, _task) = running(None, Duration::ZERO);
    for n in 0..300 {
        sleep(Duration::from_secs(2)).await;
        *world.heard.lock().unwrap() = (n % 2 == 0).then_some(0);
    }
    // Ten minutes: 2, 4, 8, 16 and 32 s apart, then a minute.
    assert!(world.dials() <= 16, "{} dials", world.dials());
    // Away for long, it is a new one.
    *world.heard.lock().unwrap() = None;
    sleep(Duration::from_mins(3)).await;
    *world.heard.lock().unwrap() = Some(0);
    let before = world.dials();
    sleep(Duration::from_secs(10)).await;
    assert!(world.dials() >= before + 2);
}

#[tokio::test(start_paused = true)]
async fn a_peer_that_connects_and_restarts_is_dialled_soon_each_time() {
    let (world, _task) = running(None, Duration::from_millis(100));
    // It failed for long before.
    sleep(Duration::from_mins(3)).await;
    *world.heard.lock().unwrap() = None;
    sleep(Duration::from_mins(3)).await;
    world.answers.store(true, Relaxed);
    for n in 0..10 {
        let before = world.dials();
        *world.heard.lock().unwrap() = Some(0);
        let back = Instant::now();
        while world.dials() == before {
            sleep(Duration::from_millis(10)).await;
        }
        let took = back.elapsed();
        assert!(took <= Duration::from_secs(4), "{n}: {took:?}");
        // Connected, it is not near; then it goes and comes back.
        *world.heard.lock().unwrap() = None;
        sleep(Duration::from_secs(3)).await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_relay_that_comes_and_goes_makes_no_storm() {
    let (relay, state) = watch::channel(ConnectionState::Down);
    let (world, _task) = running(Some(state), HOUR);
    for _ in 0..200 {
        sleep(Duration::from_secs(3)).await;
        relay.send_replace(ConnectionState::Up);
        relay.send_replace(ConnectionState::Connecting);
        sleep(Duration::from_millis(10)).await;
        relay.send_replace(ConnectionState::Up);
        sleep(Duration::from_millis(10)).await;
        relay.send_replace(ConnectionState::Down);
    }
    assert_eq!(world.most.load(Relaxed), 1);
    // Ten minutes: at most those of a peer that does not answer at once.
    assert!(world.dials() <= 16, "{} dials", world.dials());
}

#[tokio::test(start_paused = true)]
async fn it_ends_with_the_work() {
    let (world, mut task) = running(None, HOUR);
    sleep(Duration::from_secs(3)).await;
    assert_eq!(world.under.load(Relaxed), 1);
    task.shutdown().await;
    assert_eq!(world.under.load(Relaxed), 0);
}

#[test]
fn only_a_paired_device_is_dialled() {
    let (mut a, b): (State, State) = (state_at(1_700_000_000), state_at(1_700_000_000));
    let node = EndpointId::from_bytes(&node_key(&b).unwrap().public()).unwrap();
    assert!(!net::paired(&a, &node), "a stranger");
    a.devices.push(Device {
        card: b.card.clone().unwrap(),
        ..Device::default()
    });
    assert!(net::paired(&a, &node));
    a.devices[0].ended_by_peer = true;
    assert!(!net::paired(&a, &node), "an ended relation");
    a.devices.clear();
    assert!(!net::paired(&a, &node), "a removed device");
}

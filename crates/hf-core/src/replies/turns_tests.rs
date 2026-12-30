//! An answer that finds every turn taken waits for one.

use super::*;
use hf_transport_iroh::{Allow, Config, IrohTransport};

#[tokio::test]
async fn an_answer_beyond_the_turns_waits_and_is_not_dropped() {
    let key = iroh::SecretKey::from_bytes(&[9; 32]);
    let mut config = Config::new(key, Allow(Arc::new(|_| true)));
    (config.mdns, config.port_mapping) = (false, false);
    let direct = Arc::new(IrohTransport::bind(config).await.unwrap());
    let (messages, _) = tokio::sync::mpsc::unbounded_channel();
    let replier = Replier::new(State::default(), direct, None, messages);
    let taken = Arc::clone(&replier.permits);
    let taken = taken.acquire_many(u32::try_from(TURNS).unwrap()).await;
    let answer = |n: usize| Answer {
        to: [7; 32],
        pipe: false,
        reply: Reply::Retry {
            transfer: [1; 16],
            chunks: vec![n as u64],
            attempt: 1,
        },
    };
    // The list of those that wait has an end too.
    let posted = replier.post((0..WAITING + 5).map(answer).collect());
    assert_eq!(posted.len(), WAITING);
    tokio::task::yield_now().await;
    assert!(posted.iter().all(|task| !task.is_finished()));
    assert!(!replier.idle());
    drop(taken);
    for task in posted {
        task.await.unwrap();
    }
    assert!(replier.idle());
    assert_eq!(replier.waiting.available_permits(), WAITING);
}

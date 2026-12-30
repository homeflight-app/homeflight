//! How soon a hold goes, with the queue's real waits.

use super::*;

/// The queue has its real wait: what brings the holds is their target, not the next look.
#[tokio::test(flavor = "multi_thread")]
async fn holds_arrive_within_seconds_and_one_with_a_part_missing_stays() {
    let t = trio().await;
    let whole = sealed(&t).await;
    let part = Sealed {
        tid: [2; 16],
        head: whole.head.clone(),
        chunks: whole.chunks.clone(),
    };
    let part = Sealed {
        head: {
            let mut head = Head::receive(&part.head).unwrap();
            head.header.transfer_id = part.tid;
            head.encode()
        },
        ..part
    };
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&part, DAY).await;
    stored(&t, &part).await;
    // As a cut leaves it: its last object never came.
    let record = held(&t, part.tid).join("record.json");
    t.a.stop().await;
    let mut cut: serde_json::Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    cut["objects"].as_array_mut().unwrap().pop();
    fs::write(&record, serde_json::to_vec(&cut).unwrap()).unwrap();
    t.a.start().await;
    b.hand_over(&whole, DAY).await;
    stored(&t, &whole).await;
    // The first looks are over.
    tokio::time::sleep(Duration::from_secs(12)).await;
    let back = std::time::Instant::now();
    received_by_c(&t).await;
    let took = back.elapsed();
    assert!(took < Duration::from_secs(15), "{took:?}");
    until(|| !held(&t, whole.tid).exists()).await;
    assert!(held(&t, part.tid).exists(), "dropped in silence");
    t.a.stop().await;
    t.c.stop().await;
}

/// Its target was there all the time and says nothing: the hold goes once it is whole, after
/// the 10 s of a direct path that does not answer.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_just_completed_goes_at_once() {
    let t = trio().await;
    let sealed = sealed(&t).await;
    let mut c = Raw::new(&t, "c").await;
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    // The first looks are over.
    tokio::time::sleep(Duration::from_secs(3)).await;
    b.hand_over(&sealed, DAY).await;
    let whole = std::time::Instant::now();
    taken(&mut c, &sealed).await;
    assert!(
        whole.elapsed() < Duration::from_secs(15),
        "{:?}",
        whole.elapsed()
    );
    t.a.stop().await;
}

/// Its target comes back and says nothing, when the queue already waits a minute for its next look.
#[tokio::test(flavor = "multi_thread")]
async fn a_target_that_says_nothing_is_seen_within_half_a_minute() {
    let t = trio().await;
    let sealed = sealed(&t).await;
    t.a.start().await;
    let b = Raw::new(&t, "b").await;
    b.hand_over(&sealed, DAY).await;
    stored(&t, &sealed).await;
    tokio::time::sleep(Duration::from_secs(48)).await;
    let mut c = Raw::new(&t, "c").await;
    let back = std::time::Instant::now();
    taken(&mut c, &sealed).await;
    assert!(
        back.elapsed() < Duration::from_secs(32),
        "{:?}",
        back.elapsed()
    );
    t.a.stop().await;
}

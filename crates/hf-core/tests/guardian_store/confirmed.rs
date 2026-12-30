//! A guardian says that it keeps a hold once it has all of it, and again when it is asked.

use std::time::Duration;

use hf_core::control::{self, Reply};
use hf_core::{peer, state};
use hf_crypto::kdf::hash;

use super::common::trio::trio;
use super::{CHUNK, Sender, head, held, stored, until};

/// What `a` says next, its card aside, within `secs`.
async fn answer(b: &mut Sender, secs: u64) -> Option<Reply> {
    let answered = async {
        loop {
            let mut bytes = Vec::new();
            if b.inbox.next(&mut bytes).await.is_err() {
                continue;
            }
            match control::open(&b.state, &bytes, state::now()).unwrap().1 {
                Reply::Card(_) => {}
                reply => return reply,
            }
        }
    };
    let answered = tokio::time::timeout(Duration::from_secs(secs), answered);
    answered.await.ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_whole_hold_is_confirmed_and_again_after_a_restart() {
    let t = trio().await;
    t.a.start().await;
    let mut b = Sender::new(&t).await;
    let tid = [1; 16];
    let kept = Reply::Ack {
        transfer: tid,
        manifest_hash: hash(&head(tid).encode()),
    };
    b.offer(&b.instructions(tid)).await;
    stored(&t, tid).await;
    b.put(tid, 1, CHUNK).await;
    assert_eq!(answer(&mut b, 5).await, None, "it has not all of it");
    b.put(tid, 2, CHUNK).await;
    assert_eq!(answer(&mut b, 30).await, Some(kept.clone()));
    t.a.stop().await;
    t.a.start().await;
    // The head alone, sealed anew.
    b.offer(&b.instructions(tid)).await;
    assert_eq!(answer(&mut b, 30).await, Some(kept.clone()));
    // What says that it is kept is no order to delete it; the signer's `ack` is.
    let own = Reply::Ack {
        transfer: tid,
        manifest_hash: [9; 32],
    };
    for (reply, stays) in [(kept, true), (own, false)] {
        let now = state::now();
        let to = peer::find(&b.state, "a", now).unwrap();
        let (envelope, bytes) = control::seal(&b.state, &to, &reply, now).unwrap();
        b.put(envelope, 0, &bytes).await;
        if stays {
            tokio::time::sleep(Duration::from_secs(2)).await;
            assert!(held(&t, tid).exists());
        } else {
            until(|| !held(&t, tid).exists()).await;
        }
    }
    t.a.stop().await;
}

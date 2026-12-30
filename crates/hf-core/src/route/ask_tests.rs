//! The wait for the `ack` after the last object, and a spent quota.

use super::*;

#[tokio::test]
async fn a_lost_ack_is_asked_for_with_the_head_alone() {
    let (_tmp, mut spool) = spool(2);
    let mut link = Answering::new(&[(4, b'a')]);
    let mut clock = FakeClock::new();
    let mut watch = watching(&spool);
    watch.wait = ACK_WAIT;
    let mut retrier = retrier(&mut spool, &mut clock, 0);
    retrier.watch = Some(watch);
    let sent = retrier.run(None::<NoLink>, Some(&mut link), || {}).await;
    sent.unwrap();
    assert_eq!(link.sent, [0, 1, 2, 0]);
}

#[tokio::test]
async fn quota_exceeded_is_not_retried() {
    struct Quota<'a>(&'a mut u32);
    impl Link for Quota<'_> {
        async fn send(&mut self, _n: u64, _bytes: Vec<u8>) -> Result<Route, Error> {
            *self.0 += 1;
            Err(Error::Relay(hf_proto::Error::QuotaExceeded.into()))
        }
        async fn restart(&mut self) {}
    }
    let (_tmp, mut spool) = spool(1);
    let mut clock = FakeClock::new();
    let mut tries = 0;
    let error = retrier(&mut spool, &mut clock, 60)
        .run(None::<NoLink>, Some(Quota(&mut tries)), || {})
        .await
        .unwrap_err();
    assert_eq!(tries, 1);
    assert!(clock.waits.is_empty());
    assert!(matches!(&error, Error::QuotaToday { .. }), "{error}");
    let text = error.to_string();
    assert!(text.contains("resets at 00:00 UTC"), "{text}");
    assert!(text.contains(&hex::encode(TID)), "{text}");
}

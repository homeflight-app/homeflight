use std::collections::VecDeque;
use std::time::Duration;

use super::*;
use crate::control::Reply;
use crate::state::Home;

const TID: Id16 = [4; 16];

#[derive(Default)]
struct FakeClock {
    t: Duration,
    waits: Vec<Duration>,
}
impl FakeClock {
    fn new() -> Self {
        Self::default()
    }
}
impl Clock for FakeClock {
    fn now(&self) -> Duration {
        self.t
    }
    async fn wait(&mut self, wait: Duration) {
        self.waits.push(wait);
        self.t += wait;
    }
}
struct FakeDirect {
    fail_at: Option<u64>,
    gone: bool,
    fail_always: bool,
    sent: Vec<u64>,
}
impl FakeDirect {
    fn new(fail_at: Option<u64>) -> Self {
        Self {
            fail_at,
            gone: false,
            fail_always: false,
            sent: Vec::new(),
        }
    }
    fn failing() -> Self {
        Self {
            fail_always: true,
            ..Self::new(None)
        }
    }
}
impl Link for FakeDirect {
    async fn send(&mut self, n: u64, _bytes: Vec<u8>) -> Result<Route, Error> {
        if self.fail_always || self.fail_at == Some(n) {
            self.fail_at = None;
            self.fail_always |= self.gone;
            return Err(Error::Iroh("iroh failed".into()));
        }
        self.sent.push(n);
        Ok(route("direct", "direct path"))
    }
    async fn restart(&mut self) {}
}
struct FakePipe {
    fail_at: Option<u64>,
    fail_always: bool,
    sent: Vec<u64>,
}
impl FakePipe {
    fn new(fail_at: Option<u64>) -> Self {
        Self {
            fail_at,
            fail_always: false,
            sent: Vec::new(),
        }
    }
    fn failing() -> Self {
        Self {
            fail_always: true,
            ..Self::new(None)
        }
    }
}
impl Link for FakePipe {
    async fn send(&mut self, n: u64, _bytes: Vec<u8>) -> Result<Route, Error> {
        if self.fail_always || self.fail_at == Some(n) {
            self.fail_at = None;
            return Err(Error::Iroh("mailbox broken".into()));
        }
        self.sent.push(n);
        Ok(RELAY_ROUTE)
    }
    async fn restart(&mut self) {}
}
/// A stored transfer with a head and `chunks` chunk objects.
fn spool(chunks: u64) -> (tempfile::TempDir, Spool) {
    let tmp = tempfile::TempDir::new().unwrap();
    let home = Home::open(Some(tmp.path().join("home")));
    let mut spool = Spool::create(&home, TID, "f.bin", 1, "b", 100, 10_000).unwrap();
    for n in 1..=chunks {
        spool.put(n, b"x").unwrap();
    }
    spool.set_head(vec![0]).unwrap();
    (tmp, spool)
}
fn retrier<'a>(
    spool: &'a mut Spool,
    clock: &'a mut FakeClock,
    retry_for: u64,
) -> Retrier<'a, FakeClock> {
    Retrier {
        watch: None,
        spool,
        clock,
        retry_for: Duration::from_secs(retry_for),
        transfer: TID,
    }
}
impl<L: Link> Link for &mut L {
    async fn send(&mut self, n: u64, bytes: Vec<u8>) -> Result<Route, Error> {
        (**self).send(n, bytes).await
    }
    async fn restart(&mut self) {
        (**self).restart().await;
    }
}

#[tokio::test]
async fn a_cut_in_the_middle_goes_on_from_three_objects_before() {
    let (_tmp, mut spool) = spool(6);
    let mut clock = FakeClock::new();
    let mut direct = FakeDirect::new(Some(5));
    let pipe: Option<FakePipe> = None;
    let route = retrier(&mut spool, &mut clock, 60)
        .run(Some(&mut direct), pipe, || {})
        .await
        .unwrap();
    assert_eq!(route.name, "direct");
    assert_eq!(spool.delivered(), 7);
    assert_eq!(clock.waits, [Duration::from_secs(1)]);
    assert_eq!(direct.sent, [0, 1, 2, 3, 4, 0, 2, 3, 4, 5, 6]);
}

#[tokio::test]
async fn iroh_failing_goes_to_the_pipe_three_objects_back_unless_it_comes_back() {
    for gone in [true, false] {
        let (_tmp, mut spool) = spool(6);
        let mut clock = FakeClock::new();
        let (mut direct, mut pipe) = (FakeDirect::new(Some(5)), FakePipe::new(None));
        direct.gone = gone;
        let mut falls = 0;
        let route = retrier(&mut spool, &mut clock, 0)
            .run(Some(direct), Some(&mut pipe), || falls += 1)
            .await
            .unwrap();
        assert_eq!(route.name, if gone { "relay" } else { "direct" });
        assert_eq!(falls, u32::from(gone));
        assert_eq!(pipe.sent, if gone { vec![2, 3, 4, 5, 6] } else { vec![] });
        assert_eq!(spool.delivered(), 7);
    }
}

#[tokio::test]
async fn auto_starts_each_round_with_iroh() {
    let (_tmp, mut spool) = spool(3);
    let mut clock = FakeClock::new();
    let mut direct = FakeDirect::new(Some(0));
    let mut pipe = FakePipe::new(Some(0));
    let route = retrier(&mut spool, &mut clock, 60)
        .run(Some(&mut direct), Some(&mut pipe), || {})
        .await
        .unwrap();
    assert_eq!(route.name, "direct");
    assert_eq!(direct.sent, [0, 1, 2, 3]);
    assert!(pipe.sent.is_empty());
    assert_eq!(clock.t, Duration::from_secs(1));
}

#[tokio::test]
async fn it_gives_up_after_the_limit_with_the_resume_command() {
    let (_tmp, mut spool) = spool(2);
    let mut clock = FakeClock::new();
    let direct = FakeDirect::failing();
    let pipe: Option<FakePipe> = None;
    let text = retrier(&mut spool, &mut clock, 5)
        .run(Some(direct), pipe, || {})
        .await
        .unwrap_err()
        .to_string();
    assert!(text.contains("iroh failed"), "{text}");
    assert!(
        text.contains(&format!("--resume {}", hex::encode(TID))),
        "{text}"
    );
    assert_eq!(clock.t, Duration::from_secs(5));
    assert_eq!(
        clock.waits,
        [
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(2)
        ]
    );
}

#[tokio::test]
async fn the_wait_doubles_up_to_thirty_seconds() {
    let (_tmp, mut spool) = spool(1);
    let mut clock = FakeClock::new();
    let pipe: Option<FakePipe> = None;
    let _ = retrier(&mut spool, &mut clock, 100)
        .run(Some(FakeDirect::failing()), pipe, || {})
        .await
        .unwrap_err();
    assert_eq!(
        clock.waits,
        [
            Duration::from_secs(1),
            Duration::from_secs(2),
            Duration::from_secs(4),
            Duration::from_secs(8),
            Duration::from_secs(16),
            Duration::from_secs(30),
            Duration::from_secs(30),
            Duration::from_secs(9),
        ]
    );
    assert_eq!(clock.t, Duration::from_secs(100));
}

#[tokio::test]
async fn one_round_when_retry_for_is_zero_and_both_ways_are_named() {
    let (_tmp, mut spool) = spool(1);
    let mut clock = FakeClock::new();
    let direct = FakeDirect::failing();
    let pipe = FakePipe::failing();
    let text = retrier(&mut spool, &mut clock, 0)
        .run(Some(direct), Some(pipe), || {})
        .await
        .unwrap_err()
        .to_string();
    assert!(text.contains("iroh failed"), "{text}");
    assert!(text.contains("mailbox broken"), "{text}");
    assert!(text.contains("--resume"), "{text}");
    assert!(clock.waits.is_empty());
}

/// A link whose receiver answers: `answers` holds, for each object 0 it hands over, after how many sent
/// objects it arrives and its byte, `a` for the ack and `r` for a retry of chunk 2.
struct Answering {
    sent: Vec<u64>,
    answers: VecDeque<(usize, u8)>,
}
impl Answering {
    fn new(answers: &[(usize, u8)]) -> Self {
        Self {
            sent: Vec::new(),
            answers: answers.iter().copied().collect(),
        }
    }
}
impl Link for &mut Answering {
    async fn send(&mut self, n: u64, _bytes: Vec<u8>) -> Result<Route, Error> {
        self.sent.push(n);
        Ok(RELAY_ROUTE)
    }
    async fn restart(&mut self) {}
    async fn reply(&mut self, _limit: Duration) -> Option<Vec<u8>> {
        let due = self.answers.front()?.0 <= self.sent.len();
        due.then(|| self.answers.pop_front())
            .flatten()
            .map(|(_, byte)| vec![byte])
    }
}
fn watching(spool: &Spool) -> Watch<'static> {
    Watch {
        peer: [9; 32],
        transfer: TID,
        manifest_hash: Some([2; 32]),
        chunks: spool.len() as u64,
        wait: Duration::ZERO,
        asked: Asked::default(),
        open: Box::new(|bytes| {
            let reply = if bytes == b"a" {
                Reply::Ack {
                    transfer: TID,
                    manifest_hash: [2; 32],
                }
            } else {
                Reply::Retry {
                    transfer: TID,
                    chunks: vec![2],
                    attempt: 1,
                }
            };
            Some(([9; 32], reply))
        }),
    }
}
async fn answered(spool: &mut Spool, link: &mut Answering, retry_for: u64) -> Result<Route, Error> {
    let mut clock = FakeClock::new();
    let watch = Some(watching(spool));
    let mut retrier = retrier(spool, &mut clock, retry_for);
    retrier.watch = watch;
    retrier.run(None::<NoLink>, Some(link), || {}).await
}

#[tokio::test]
async fn a_retry_of_chunk_two_of_four_sends_two_three_and_four_again() {
    let (_tmp, mut spool) = spool(4);
    let mut link = Answering::new(&[(5, b'r'), (8, b'a')]);
    answered(&mut spool, &mut link, 0).await.unwrap();
    assert_eq!(link.sent, [0, 1, 2, 3, 4, 2, 3, 4]);
}

#[tokio::test]
async fn a_retry_while_sending_goes_back_at_once() {
    let (_tmp, mut spool) = spool(4);
    let mut link = Answering::new(&[(4, b'r'), (7, b'a')]);
    answered(&mut spool, &mut link, 0).await.unwrap();
    assert_eq!(link.sent, [0, 1, 2, 3, 2, 3, 4]);
}

#[tokio::test]
async fn a_fourth_retry_ends_the_send() {
    let (_tmp, mut spool) = spool(2);
    let mut link = Answering::new(&[(3, b'r'), (4, b'r'), (5, b'r'), (6, b'r')]);
    let text = answered(&mut spool, &mut link, 60)
        .await
        .unwrap_err()
        .to_string();
    assert!(text.contains("block 2"), "{text}");
    assert_eq!(link.sent, [0, 1, 2, 2, 2, 2]);
}

#[tokio::test]
async fn without_an_ack_the_transfer_stays_and_the_error_says_so() {
    let (tmp, mut spool) = spool(2);
    let mut link = Answering::new(&[]);
    let text = answered(&mut spool, &mut link, 0)
        .await
        .unwrap_err()
        .to_string();
    assert!(text.contains("did not confirm"), "{text}");
    assert!(text.contains("--resume"), "{text}");
    assert_eq!(link.sent, [0, 1, 2]);
    let dir = tmp.path().join("home/outgoing").join(hex::encode(TID));
    assert!(dir.is_dir());
}

#[tokio::test]
async fn a_round_that_lacks_only_the_ack_asks_with_the_head() {
    let (_tmp, mut spool) = spool(4);
    spool.note(4).unwrap();
    let mut link = Answering::new(&[(1, b'a')]);
    answered(&mut spool, &mut link, 0).await.unwrap();
    assert_eq!(link.sent, [0], "an answered head sends no chunk");
    let mut link = Answering::new(&[(2, b'a')]);
    answered(&mut spool, &mut link, 0).await.unwrap();
    assert_eq!(link.sent, [0, 4]);
    let mut clock = FakeClock::new();
    let mut pipe = FakePipe::new(None);
    let fallback = retrier(&mut spool, &mut clock, 0);
    let direct = Some(FakeDirect::failing());
    let _ = fallback.run(direct, Some(&mut pipe), || {}).await;
    assert_eq!(pipe.sent, [0]);
}

#[test]
fn prune_removes_a_stuck_sealing_spool() {
    let tmp = tempfile::TempDir::new().unwrap();
    let home = Home::open(Some(tmp.path().join("home")));
    let dir = tmp.path().join("home/outgoing").join(hex::encode(TID));
    crate::outgoing::Spool::create(&home, TID, "f", 1, "b", 100, 10_000).unwrap();
    crate::outgoing::prune(&home, 3_701);
    assert!(!dir.exists());
}

#[path = "route/ask_tests.rs"]
mod ask;

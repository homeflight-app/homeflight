use std::sync::Arc;

use super::{ALLOCS, Incoming, OBJECTS, Pool, Step, fit};
use hf_proto::envelope::chunk::object_max;
#[cfg(feature = "iroh")]
use {
    super::Source,
    crate::service::moved::Moved,
    hf_proto::envelope::chunk::ObjectHeader,
    hf_transport_iroh::{Allow, Config, IrohTransport},
    std::time::Duration,
    tokio::time::Instant,
};

#[test]
fn fit_makes_room_for_the_declared_length_once() {
    let mut buf = Vec::new();
    fit(&mut buf, 1, 4096).unwrap();
    assert_eq!(buf.capacity(), 4096);
    assert!(fit(&mut buf, 1, object_max(1) + 1).is_err());
    assert!(fit(&mut buf, 1, 0).is_err(), "no object is empty");
}

#[tokio::test]
async fn a_hundred_objects_allocate_at_most_objects_buffers() {
    ALLOCS.set(0);
    let pool = Pool::new();
    for i in 0..100 {
        let mut bytes = pool.take().await.unwrap();
        fit(&mut bytes, 1, 64 * 1024).unwrap();
        bytes.resize(64 * 1024, 0);
        drop(Incoming {
            seen: None,
            transfer: [0; 16],
            n: i,
            bytes,
            pipe: false,
            pool: Some(Arc::clone(&pool)),
        });
    }
    let allocs = ALLOCS.get();
    assert!(
        allocs <= OBJECTS,
        "{allocs} buffers allocated for 100 objects"
    );
}

#[cfg(feature = "iroh")]
#[tokio::test]
async fn a_chunk_cut_on_the_direct_path_is_left_to_its_sender() {
    let bind = |key: u8| {
        let key = iroh::SecretKey::from_bytes(&[key; 32]);
        let mut config = Config::new(key, Allow(Arc::new(|_| true)));
        (config.mdns, config.port_mapping) = (false, false);
        IrohTransport::bind(config)
    };
    let (a, b) = (bind(1).await.unwrap(), bind(2).await.unwrap());
    let header = ObjectHeader {
        transfer_id: [3; 16],
        n: 1,
        length: 100,
        ..ObjectHeader::default()
    };
    let (pool, moved) = (Pool::new(), Moved::default());
    // The bytes end early: the stream is cut after its header.
    let short = std::io::Cursor::new(vec![0; 10]);
    let upload = a.send_object(b.addr(), &header, short);
    let (result, step) = tokio::join!(upload, async {
        let object = b.accept().await.unwrap();
        super::direct::read_direct(object, &pool, &moved).await
    });
    assert!(result.is_err());
    // Its sender saw it fail and sends it again: asking would have it sent twice.
    assert!(matches!(step, Step::Skip));
}

#[cfg(feature = "iroh")]
#[tokio::test]
async fn what_senders_were_told_arrived_is_handed_over_when_a_round_ends() {
    let bind = |key: u8| {
        let key = iroh::SecretKey::from_bytes(&[key; 32]);
        let mut config = Config::new(key, Allow(Arc::new(|_| true)));
        (config.mdns, config.port_mapping) = (false, false);
        IrohTransport::bind(config)
    };
    let (a, b) = (bind(4).await.unwrap(), Arc::new(bind(5).await.unwrap()));
    let mut source = Source::new(Some(Arc::clone(&b)), None, Arc::default());
    // As many as a connection confirms with none read: more than the buffers hold.
    for id in 1..5 {
        let header = ObjectHeader {
            transfer_id: [id; 16],
            n: 0,
            length: 10,
            ..ObjectHeader::default()
        };
        let body = std::io::Cursor::new(vec![id; 10]);
        a.send_object(b.addr(), &header, body).await.unwrap();
    }
    let until = Instant::now() + Duration::from_secs(10);
    let mut got = Vec::new();
    while let Some(object) = source.rest(until, |quiet| quiet).await {
        got.push(object.transfer[0]);
    }
    assert_eq!(got, [1, 2, 3, 4]);
    assert!(Instant::now() < until, "it ends when nothing is left");
    // What is never quiet ends at its time.
    let start = Instant::now();
    let until = start + Duration::from_millis(200);
    assert!(source.rest(until, |_| false).await.is_none());
    assert!(start.elapsed() < Duration::from_secs(2));
    // Past its time, what is here already is handed over all the same: more than the channel holds.
    for id in 5..9 {
        let header = ObjectHeader {
            transfer_id: [id; 16],
            n: 0,
            length: 10,
            ..ObjectHeader::default()
        };
        let body = std::io::Cursor::new(vec![id; 10]);
        a.send_object(b.addr(), &header, body).await.unwrap();
    }
    let mut late = 0;
    while source.rest(until, |_| false).await.is_some() {
        late += 1;
    }
    assert_eq!(late, 4);
    source.close().await;
}

/// Gives a byte every tenth of a second.
#[cfg(feature = "iroh")]
fn trickle(length: usize) -> impl tokio::io::AsyncRead + Unpin {
    use tokio::io::AsyncWriteExt;
    let (mut from, to) = tokio::io::duplex(1);
    tokio::spawn(async move {
        for _ in 0..length {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if from.write_all(&[1]).await.is_err() {
                return;
            }
        }
    });
    to
}

/// More slow devices than buffers, each with a second object behind; and one that is not slow.
#[cfg(feature = "iroh")]
#[tokio::test]
async fn slow_senders_do_not_hold_back_another() {
    use tokio::time::timeout;
    const LIMIT: Duration = Duration::from_secs(7);
    let bind = |key: u8| {
        let key = iroh::SecretKey::from_bytes(&[key; 32]);
        let mut config = Config::new(key, Allow(Arc::new(|_| true)));
        (config.mdns, config.port_mapping) = (false, false);
        IrohTransport::bind(config)
    };
    let header = |id: u8, n, length| ObjectHeader {
        transfer_id: [id; 16],
        n,
        length,
        ..ObjectHeader::default()
    };
    let b = Arc::new(bind(31).await.unwrap());
    let mut source = Source::new(Some(Arc::clone(&b)), None, Arc::default());
    // They stay: what is confirmed and not read yet goes with its connection.
    let (mut sending, mut slow) = (Vec::new(), Vec::new());
    // No transfer has the id 0: that is a greeting.
    for id in 1..4 {
        let a = Arc::new(bind(20 + id).await.unwrap());
        slow.push(Arc::clone(&a));
        for n in 1..3 {
            let (a, to) = (Arc::clone(&a), b.addr());
            sending.push(tokio::spawn(async move {
                let body = trickle(100);
                a.send_object(to, &header(id, n, 100), body).await.unwrap();
            }));
            // In this order.
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
    }
    let quick = bind(30).await.unwrap();
    let body = std::io::Cursor::new(vec![1; 10]);
    let head = header(9, 0, 10);
    let sent = quick.send_object(b.addr(), &head, body);
    let (sent, got) = tokio::join!(sent, timeout(LIMIT, source.next()));
    sent.unwrap();
    assert_eq!(got.expect("held back").unwrap().transfer, [9; 16]);
    // The slow ones come whole, each device's in order.
    let mut seen = [0; 3];
    for _ in 0..6 {
        let object = timeout(Duration::from_secs(40), source.next()).await;
        let object = object.expect("a slow one is lost").unwrap();
        assert_eq!(object.bytes.len(), 100);
        let last = &mut seen[usize::from(object.transfer[0]) - 1];
        *last += 1;
        assert_eq!(object.n, *last);
    }
    for task in sending {
        task.await.unwrap();
    }
    assert!(source.pool.whole());
    source.close().await;
}

#[cfg(feature = "iroh")]
#[tokio::test]
async fn a_chunk_of_a_transfer_not_accepted_is_not_read_and_a_closed_endpoint_ends_the_round() {
    use tokio::time::timeout;
    let bind = |key: u8| {
        let key = iroh::SecretKey::from_bytes(&[key; 32]);
        let mut config = Config::new(key, Allow(Arc::new(|_| true)));
        (config.mdns, config.port_mapping) = (false, false);
        IrohTransport::bind(config)
    };
    let (a, b) = (bind(6).await.unwrap(), Arc::new(bind(7).await.unwrap()));
    let moved = Arc::new(Moved::default());
    moved.hold([1; 16]);
    let mut source = Source::new(Some(Arc::clone(&b)), None, Arc::clone(&moved));
    for (id, n) in [(1, 1), (2, 0)] {
        let header = ObjectHeader {
            transfer_id: [id; 16],
            n,
            length: 10,
            ..ObjectHeader::default()
        };
        let body = std::io::Cursor::new(vec![id; 10]);
        // The held one may be refused to its sender: only what is read here matters.
        let _ = a.send_object(b.addr(), &header, body).await;
    }
    let got = timeout(Duration::from_secs(30), source.next()).await;
    assert_eq!(got.unwrap().unwrap().transfer, [2; 16]);
    b.close().await;
    let ended = timeout(Duration::from_secs(30), source.next()).await;
    let ended = ended.unwrap().err().map(|e| e.to_string());
    assert_eq!(ended.as_deref(), Some("transfer: the endpoint closed"));
    source.close().await;
}

/// A head that did not come whole has nothing to be asked for; a chunk is handed on empty, which is what
/// has its sender asked again.
#[tokio::test]
async fn an_object_cut_on_the_pipe_is_asked_for_only_when_it_is_a_chunk() {
    let pool = Pool::new();
    let bytes = pool.take().await.unwrap();
    assert!(matches!(super::lost([4; 16], 0, bytes, &pool), Step::Skip));
    assert!(pool.whole(), "the buffer goes back");
    let mut bytes = pool.take().await.unwrap();
    bytes.extend_from_slice(b"half");
    let Step::Send(object) = super::lost([4; 16], 3, bytes, &pool) else {
        unreachable!("a chunk is handed on");
    };
    assert_eq!((object.transfer, object.n), ([4; 16], 3));
    assert!(object.bytes.is_empty() && object.pipe);
}

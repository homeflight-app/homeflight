//! How long an object may wait on a connection that is alive and on which nothing moves: its peer is there
//! and does not read.

use std::pin::pin;
use std::time::Duration;

use iroh::endpoint::Connection;
use tokio::time::{Instant, timeout};

use crate::Error;

/// The limit of whoever asks for none. A receiver that writes to a slow disk reads nothing for a while.
pub(crate) const STILL: Duration = Duration::from_mins(1);

/// Counts that change while the bytes of any stream leave or the peer reads them: also on a network so slow
/// that no write ends for minutes, and while another stream has the peer's attention. The acknowledgements
/// and keep-alives of a peer that reads nothing change none.
fn movement(conn: &Connection) -> [u64; 4] {
    let stats = conn.stats();
    let read = stats.frame_rx;
    let left = stats.frame_tx.stream;
    [
        left,
        read.max_data,
        read.max_stream_data,
        read.max_streams_uni,
    ]
}

/// What `step` ends with, or `Timeout` once nothing has moved on `conn` for `still`.
pub(crate) async fn moving<T>(
    conn: &Connection,
    still: Duration,
    step: impl Future<Output = T>,
) -> Result<T, Error> {
    let mut step = pin!(step);
    let (mut seen, mut since) = (movement(conn), Instant::now());
    loop {
        if let Ok(done) = timeout(still / 8, &mut step).await {
            return Ok(done);
        }
        let now = movement(conn);
        if now != seen {
            (seen, since) = (now, Instant::now());
        } else if since.elapsed() >= still {
            return Err(Error::Timeout);
        }
    }
}

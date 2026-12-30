//! Taking a relay's address again after a restart.

use std::io::ErrorKind;
use std::net::{SocketAddr, TcpListener};
use std::time::{Duration, Instant};

/// Listens at `addr`, which a runtime shut down in the background may hold for a moment more.
pub fn retrying(addr: SocketAddr) -> TcpListener {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        match TcpListener::bind(addr) {
            Err(e) if e.kind() == ErrorKind::AddrInUse && Instant::now() < end => {
                std::thread::sleep(Duration::from_millis(10));
            }
            bound => {
                let listener = bound.unwrap();
                listener.set_nonblocking(true).unwrap();
                return listener;
            }
        }
    }
}

/// [`retrying`] for a relay behind a slow line: its sockets hold little, or megabytes that left the sender
/// would still be on their way, with nothing moving there, for as long as a test's limits. In a runtime.
pub fn narrow(addr: SocketAddr) -> tokio::net::TcpListener {
    const HELD: u32 = 64 * 1024;
    // Waits for the address, and leaves it.
    drop(retrying(addr));
    let socket = tokio::net::TcpSocket::new_v4().unwrap();
    socket.set_reuseaddr(true).unwrap();
    socket.set_recv_buffer_size(HELD).unwrap();
    socket.set_send_buffer_size(HELD).unwrap();
    socket.bind(addr).unwrap();
    socket.listen(64).unwrap()
}

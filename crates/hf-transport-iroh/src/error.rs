use std::fmt;

/// Why a transport call failed.
#[derive(Debug)]
pub enum Error {
    /// The configuration names a public n0 relay; only our own relays are allowed.
    PublicRelay,
    /// The endpoint could not be bound.
    Bind(String),
    /// The peer could not be reached, or closed the connection (an unknown node id is closed with code 1).
    Connect(String),
    /// A stream failed.
    Stream(String),
    /// The object header is not valid (§6.1, §6.2 rule 7).
    Header(hf_proto::Error),
    /// The bytes on a stream are not exactly the declared length.
    Length,
    /// A stream timed out.
    Timeout,
    /// The transport is closed.
    Closed,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::PublicRelay => write!(f, "public n0 relay in the configuration"),
            Error::Bind(e) => write!(f, "bind: {e}"),
            Error::Connect(e) => write!(f, "connect: {e}"),
            Error::Stream(e) => write!(f, "stream: {e}"),
            Error::Header(e) => write!(f, "object header: {e:?}"),
            Error::Length => write!(f, "object bytes do not match the declared length"),
            Error::Timeout => write!(f, "stream timed out"),
            Error::Closed => write!(f, "transport closed"),
        }
    }
}

impl std::error::Error for Error {}

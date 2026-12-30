//! The number of the format of what a home keeps. A version that finds a higher one than it knows reads and
//! writes nothing there: it would lose what it does not know.

use serde::{Deserialize, Serialize};

use crate::error::Error;

/// The format this version writes, of the state and of the list of transfers. It goes up when a version before
/// would lose or misread something.
const FORMAT: u64 = 1;

/// What every format says of itself; one from before there was a number says nothing.
#[derive(Deserialize)]
struct Numbered {
    #[serde(default)]
    format: u64,
}

/// `body` with the number it is written with.
#[derive(Serialize)]
pub(crate) struct Written<T> {
    format: u64,
    #[serde(flatten)]
    body: T,
}

pub(crate) fn written<T>(body: T) -> Written<T> {
    Written {
        format: FORMAT,
        body,
    }
}

/// # Errors
/// `Newer` when `plain` has a higher number than this version knows; `Json` when it does not say.
pub(crate) fn known(plain: &[u8]) -> Result<(), Error> {
    let numbered: Numbered = serde_json::from_slice(plain)?;
    if numbered.format > FORMAT {
        return Err(Error::Newer);
    }
    Ok(())
}

//! Unwrapping for a generator whose inputs are fixed: a failure is a bug in the generator itself.

use std::fmt::Debug;

/// Returns the value or ends the process with a message on stderr.
pub trait Must<T> {
    /// Returns the value, or exits with status 1.
    fn must(self) -> T;
}

impl<T, E: Debug> Must<T> for Result<T, E> {
    fn must(self) -> T {
        match self {
            Ok(v) => v,
            Err(e) => {
                eprintln!("vectorgen: {e:?}");
                std::process::exit(1)
            }
        }
    }
}

impl<T> Must<T> for Option<T> {
    fn must(self) -> T {
        if let Some(v) = self {
            v
        } else {
            eprintln!("vectorgen: missing value");
            std::process::exit(1)
        }
    }
}

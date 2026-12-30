//! One setting of glibc's `malloc`, for the app on Linux. Empty on any other system.
#![cfg(all(target_os = "linux", target_env = "gnu"))]

/// From this size on, a block goes back to the system as soon as it is freed.
const LARGE: libc::c_int = 1024 * 1024;

/// Makes large blocks go back to the system when they are freed; to be called first in `main`.
///
/// glibc does so by itself only until the first one is freed: then it raises its limit up to 32 MiB, and
/// each thread's arena keeps the 16 MiB buffers of the engine for good. A limit that is set stays.
/// Returns whether glibc took it; without it the app only holds more memory.
#[must_use]
#[allow(unsafe_code)]
pub fn give_back_large() -> bool {
    // SAFETY: `mallopt` takes two integers, no pointer, and glibc allows it at any time, from any thread.
    unsafe { libc::mallopt(libc::M_MMAP_THRESHOLD, LARGE) == 1 }
}

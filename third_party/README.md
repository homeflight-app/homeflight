# Copies of other people's crates

Each is the published crate, changed as little as can be, and takes the place of the one on crates.io by
`[patch.crates-io]` in `Cargo.toml` and `fuzz/Cargo.toml`. The tests, examples and repository files of
each are left out; `diff -r` against the published crate shows the rest of what changed. Its licence files stay with it.

- `n0-dns-resolver` 0.1.2 (MIT or Apache-2.0): only macOS links `system-configuration`. The App Store refuses an app
  that names `SCDynamicStore`, which iOS does not make public, even if it is never called. On iOS the crate finds no
  system servers; we ask it for none, since iroh resolves with `getaddrinfo` (`crates/hf-transport-iroh/src/names.rs`).
  To drop the copy: a published version that does the same.
- `tauri-plugin-single-instance` 2.5.5 (MIT or Apache-2.0): on macOS its socket is in the user's own temporary
  directory. In `/tmp`, two accounts of one Mac share it, and the second one runs with no lock at all.
  To drop the copy: a published version with a socket for each user.

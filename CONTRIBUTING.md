# Working on Homeflight

Code from others is not accepted yet: the author publishes the phone apps, which are not free software, with this same
engine, and an agreement for that has still to be written. Reports of faults are welcome, and those of security go in
private (`SECURITY.md`). This page is for whoever builds or changes the code.

## Language

Code, comments, commits and documents are in English. What the apps say comes from `i18n/`, never from the code.

## Checks

- `scripts/verify changed` checks what you changed: sizes, format, clippy and the tests of the changed crates and of those
  that depend on them. `scripts/install-hooks` makes it run before each commit, after gitleaks (if it is installed) has
  looked for secrets in what is staged.
- `scripts/verify full` checks everything, as CI does. It needs Node.js 22.22.2 or later (Debian 13's builds
  the app, but does not run its tests), and it says which other tools it lacks.
- `scripts/fuzz-all` runs every fuzz target (`fuzz/README.md`).
- They build in `~/.cache/homeflight/target`, with 8 jobs and 4 test threads unless `CARGO_BUILD_JOBS` and
  `RUST_TEST_THREADS` say otherwise, and wait while the disk has less than 15 GB free (`HF_MIN_BUILD_GB`).

## Limits

- No source file over 400 lines (`scripts/check-sizes`), no function over 60 lines and a cognitive complexity of 20 at
  most (`clippy.toml`). Split instead of raising them.
- `scripts/budget.txt` has the most lines each part may have. A change that raises one says why
  (`HF_RAISE_CAP=1 scripts/check-budget`).
- Rust: no `unwrap`, `expect`, `panic!`, `todo!` or `dbg!` outside tests, and no `println!` outside binaries. `unsafe` is
  forbidden except in `hf-ffi`, `hf-malloc` and the desktop app's `notices/mac.rs` and `firewall.rs`.
- Every crate of the workspace has `[lints] workspace = true`, but those three, which repeat its table to allow `unsafe`.

## The protocol

`spec/wire.md` rules. A change of a field, a key number, a type number or a domain string of a signed or wire structure
starts there, with its CDDL (`spec/cddl/`) and its vectors (`tools/vectorgen`, `spec/vectors/`). Numbers marked
"reserved" are never used again.

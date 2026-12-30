# Fuzzing hf-proto

One `cargo-fuzz` target per decoder of `hf-proto` and `open` for `hf-crypto`'s envelope opener. Each checks
that no input panics and that every accepted input re-encodes to the same bytes and is a well-formed item
(`check_item`). Standalone crate (nightly, libFuzzer); corpus, artifacts and build output stay outside the repo
(except the regressions below). `scripts/fuzz-all [seconds] [targets-at-once]` builds every target once and runs
them in parallel (default 300 s each, 6 at once; corpora, logs and one report per run in
`~/.cache/homeflight/fuzz/`); a crash is copied to `fuzz/regressions/<target>/` and later runs replay those
first. To run one by hand:

```sh
cache=$HOME/.cache/homeflight/fuzz
cargo +nightly fuzz run --fuzz-dir fuzz --target-dir "$HOME/.cache/homeflight/target/slot-a-fuzz" <target> \
  "$cache/corpus/<target>" -- -max_total_time=60 -artifact_prefix="$cache/artifacts/<target>-"
```

Targets: `envelope_header`, `head`, `object_header`, `pull_request`, `pull_done`, `manifest`,
`signed_manifest` (also `decode_padded` and `open`), `check_item`, and for the identity messages
`signed_prekey`, `signed_card`, `token_rotate`, `relation_sync`; for holders and control messages `object_zero` (hold head or plain
head), `signed_hold`, `control` (every control type through `Control`) and `note` (envelope note and
receive prefs), `note_text` (`hf-note`'s `first_url`, `check_link` and `clean_text` on the input as lossy
UTF-8); for pairing `invite` (also
`from_link`), `pair_relay_frame`, `pair_msg`, `pair_fragment`, `pair_transport`, and `pair_handshake` (`hf-crypto`'s `Inviter` and `Joiner`
fed the input as a peer message at each step that reads one); for push `wake_token`,
`wake_body` (also `open`), `signed_push_keys`, `push_request`, `push_result`; for the relay API
`live_to_client`, `live_to_relay`,
`capabilities`, `relay_body` (the other bodies, chosen by the first byte), `relay_text` (paths and
header values), `relay_admit` (`hf-relay`'s checks between `hello` and `welcome`) and `relay_owner`
(`owner::authenticate`); `open` (`hf-crypto` `Opener::open` on heads, seeded with the heads of `manifest.json` and
`resend.json`), and `open_chunk` (`Opener::chunk` on mutated chunks of `manifest-kind1`, with a sink that
asserts a refused chunk never commits); `file_name` (`hf-core`'s `partial::sanitise`, which makes a received name
safe on every system). `scripts/verify full` builds every target with `cargo +nightly check`. Seed each corpus with the accepted items
of `spec/vectors/*.json`.

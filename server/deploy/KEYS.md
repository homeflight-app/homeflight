# The push keys

`hf-push` opens wake tokens with a box key. `hf-relay` publishes the box keys in a list signed with a second
key that **never goes on the server**; the apps pin its public half (`crates/hf-core/src/push_signer.rs`).
Run these commands on your own computer, with `hf-push` from this repository (`cargo build --release --locked
-p hf-push`, in `target/release/`). Keep both secret files
there, off the server, with a backup of the signer file.

## First set-up

```sh
hf-push keys new-signer --out push_signer.key
# Prints the signer's public key (64 hex): the constant in crates/hf-core/src/push_signer.rs.
# push_signer.key holds the seed (0600). Never copy it to the server; if it is lost, make a new one and
# ship an app build with its public key.
hf-push keys new-box --out push_key_1
# Prints the box key's public half (64 hex), the `--key` argument below.
# Copy push_key_1 to server/deploy/secrets/push_key_1 (`[[keys]] id = 1` in hf-push.toml) and close it (README, step 5).
hf-push keys sign --signer push_signer.key --key <box public hex> --valid-days 365
# Prints the signed key list as hex: put it in server/deploy/.env as HF_PUSH_KEYS_HEX=<hex>.
```

Start the server (`podman-compose up -d`); `smoke.sh` and `hf-cli relay check https://relay.<domain>` show the
published list. A list is valid for the days given (1 to 400).

## Yearly renewal

Before the list expires, sign the same box key again, replace `HF_PUSH_KEYS_HEX` in `.env`, and
`podman-compose up -d`:

```sh
hf-push keys sign --signer push_signer.key --key <box public hex> --valid-days 365
```

## Rotation

Nothing asks for it while the key is safe. Do it after a leak of the box key or of the machine, or to end a key on purpose.
What makes it delicate: a wake token carries the id of the key it was sealed to, and `sign` numbers the keys it is given
from 1. If an id goes, or comes to mean another key, before the tokens sealed to it end, `hf-push` cannot open them: for up
to 24 hours contacts cannot wake those phones, and the watches with such a token (7 days at most) are dropped. The order
below avoids it. Each `up -d` is a short cut for everybody, and a restart of `hf-relay` loses all the watches; each app
posts its own again when it connects.

Devices seal to the key with the higher id (the second `--key`) as soon as they see a list with both.

1. `hf-push keys new-box --out push_key_2` and keep the public hex it prints.
2. Copy `push_key_2` to `server/deploy/secrets/push_key_2`, close it (README, step 5: `podman unshare`), add it to `secrets` in `compose.yaml` and add
   `[[keys]] id = 2 file = "/run/secrets/push_key_2"` to `server/deploy/local/hf-push.toml` (README, step 5).
3. Sign with the old key first (id 1) and the new one second (id 2), update `HF_PUSH_KEYS_HEX`, and
   `podman-compose up -d` (this starts `hf-push` with both keys too):

```sh
hf-push keys sign --signer push_signer.key --key <old public hex> --key <new public hex> --valid-days 365
```

4. After 14 days, when no token of the old key is left, the new key takes id 1 **and keeps id 2**: copy `push_key_2` over
   `secrets/push_key_1` (`cp -f`), close it again, leave both `[[keys]]` entries (they now hold the same key), sign with
   the new key alone (it becomes id 1), replace `HF_PUSH_KEYS_HEX`, and `up -d`. The tokens already sealed to id 2 are
   opened as before:

```sh
hf-push keys sign --signer push_signer.key --key <new public hex> --valid-days 365
```

5. After another 14 days, when no token of id 2 is left, remove its `[[keys]]` entry and its secret, and `up -d`. Do not
   start another rotation before this.

After a leak the order is the same, started at once. Devices seal to the new key as soon as they see the list, and that
`hf-push` still opens the old tokens gives the thief nothing: what they can read with the old key is the push token inside
those tokens, whether the server keeps that key or not.

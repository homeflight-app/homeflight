# Pair two machines with `hf-cli`

`hf-cli` is the engine from the command line: identity, relay, pairing, sending and receiving. The two computers can
be two machines, or one machine with two state folders (`--home`).

## 1. Build

```sh
cargo build --release --locked -p hf-cli -p hf-relay
export PATH="$PWD/target/release:$PATH"     # in each terminal you use
```

## 2. A relay (once per computer)

For a trial on your own network, on one machine, with its address in place of `192.0.2.10`:

```sh
cat > relay.toml <<'EOF'
dev = true
listen = "0.0.0.0:8080"
origin = "http://192.0.2.10:8080"
EOF
hf-relay --config relay.toml
```

`origin` must be exactly the address the computers register with. On each computer:

```sh
hf-cli init --name laptop          # another name on the other one
hf-cli relay set http://192.0.2.10:8080 --dev
```

`relay set` registers with the relay (a proof of work). An `https://` relay needs no `--dev`; `--pin-cert relay.der`
trusts a self-signed certificate (DER, not PEM). `--iroh-relay https://iroh.example` sets an `iroh-relay` of your own for
the direct path across the Internet, and `--iroh-pin-cert` pins its certificate. The public relays of n0 are refused.

## 3. Pair

By link, which is also the text of a QR code. On one computer, then on the other:

```sh
hf-cli pair invite
hf-cli pair join 'https://homeflight.app/i#...'
```

Or by a code of nine digits, when both use the same relay:

```sh
hf-cli pair code
hf-cli pair code-join '042 137 902'
```

Both show the name of the other computer and **four emojis**. If they are not the same on both screens, press `n`: someone
is in the middle. If they are, type `y` on each side. An invitation works once and ends after 10 minutes; a wrong
code burns its channel, and another one has to be asked for.

## 4. Send

```sh
hf-cli receive --dir ~/inbox                 # on the one that receives; --once for a single transfer
hf-cli send photo.jpg --to laptop            # on the other
```

`send` tries the direct path and then the relay (`--via direct` or `--via relay` for one only), goes on after a cut, and
ends when the other side has confirmed the whole file. `--resume <id>` goes on with a send that was stopped.

## 5. Look, and undo

```sh
hf-cli devices
hf-cli devices remove laptop                 # here only: do it on the other computer too
```

All of it is kept in `$XDG_DATA_HOME/homeflight-cli`, which only your user can read. `--json` puts the result on standard
output and the progress on standard error.

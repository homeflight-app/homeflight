# How Homeflight is made

Licence: CC-BY-4.0. This page says what the parts are and why; `wire.md` rules on every byte, and `threat-model.md` on what is
protected and what is not.

## The ideas

1. **The encryption is in the envelope, not in the channel.** Every send is an envelope, encrypted to one device and signed
   by another. It is the same bytes over a direct connection, through the relay or left with a guardian PC, so none of
   them has to be trusted with the content.
2. **The server keeps no files.** It passes them on live, tells devices about each other and wakes phones. There is nothing
   to copy when it moves to another machine, and nothing to take from it.
3. **What waits, waits on a device of a user:** in the sender's queue or on a **guardian PC**, a computer of the sender or
   of the receiver that is on.
4. **Trust is by pairs.** Two devices trust each other because somebody paired them. There is no account and no list of
   devices that a server or a stolen device could change. The price: removing a device is done on each of the others.
5. **One engine.** The protocol, the encryption and the delivery are written once, in Rust. The apps are shells: none of
   them touches encrypted bytes.
6. **What is promised and what is done come from the same function.** The one that chooses the way of a send also gives what
   the app says about it, before and after.

## The parts

| Crate | What it does |
|---|---|
| `hf-proto` | The formats: decoding with limits, and the exact bytes to sign. No input or output, no cryptography |
| `hf-crypto` | Keys, signatures, the envelope, the Noise and SPAKE2 of pairing |
| `hf-pairing` | The flows of pairing |
| `hf-identity` | Guardian PCs, and who may wake whom |
| `hf-delivery` | What will happen to a send, and what to do with what arrives |
| `hf-note` | Links and texts, made safe in one place |
| `hf-transport-iroh`, `hf-transport-relay` | The two ways |
| `hf-core` | The engine: it joins the others, keeps the state and gives the apps their interface |
| `hf-ffi` | That interface for Kotlin and Swift |
| `hf-relay`, `hf-push` | The servers |

The desktop app is one process with the engine inside, with or without a window. `hf-cli` is another shell of the same engine.

## Devices and pairs

A device makes its own keys: one that is its identity (Ed25519), one for iroh, one for its mailbox at the relay, and a
**prekey** (`age::pq`), which others encrypt to. The identity signs the **card**, which carries the rest. A prekey changes
every 7 days and is deleted after 14: what was recorded before cannot be opened with a key taken later.

Pairing gives each side the other's card and a **send token**, without which the relay lets nobody send to a mailbox. It
is by QR code or link, whose secret never goes through a server, or by a code of nine digits. The two devices are then of the
same person, or a **person relation**, where the receiver decides the folder and the first send
of someone it did not invite waits for a yes.

## The ways of a send

1. **Direct (iroh).** QUIC between the two devices, found by mDNS on a local network or through the relay
   across the Internet, with IPv6 and holes in the routers when they allow it. `hf-relay` also carries the connection when
   no hole opens, with `iroh-relay`'s protocol, and serves only devices with a mailbox there.
2. **The pipe.** HTTPS through `hf-relay`, one chunk at a time and nothing kept: the relay gives the receiver the bytes as they
   come from the sender. It is for networks where QUIC does not pass, and for a phone that wakes for a moment.
3. **Held.** With the receiver off, the sender keeps the envelope, and hands it to a guardian PC if there is one. An envelope
   waits 7 days at most, and never longer than the prekey it is sealed to.

The body is cut into chunks of 16 MiB, each encrypted on its own, with their hashes in the signed manifest. So a cut costs
one chunk, chunks may come in any order and by different ways, and a damaged one is known at once. Sizes are padded (Padmé).

The receiver signs an `ack` when it has everything, and only then does the sender say "delivered".

## The server

Four programs, each in its container, on the network that a fifth container holds: Caddy (TLS), `hf-relay`, `iroh-relay` and
`hf-push`. All their state is in memory: a restart
loses it, and the devices give it again when they connect.

- `hf-relay` knows mailboxes, not people. A device registers one with a proof of work and stays connected while it can.
  Everyone has the same limit of bytes a day, against abuse.
- `iroh-relay` only tells a device its public address, so that it finds a direct way.
- `hf-push` holds the keys of Apple and Google. A phone gives its contacts **wake tokens**, sealed to `hf-push`: neither they nor
  `hf-relay` see the phone's push token, and the notice they send is encrypted to the phone.
- A server mailbox, which would keep envelopes on the server's disk, is written and tested, and off. In production `hf-relay`
  does not start with it on.

Each device names its relay in its card, so devices of different relays can send to each other.

## What was left out, and why

- **A signed list of a user's devices**, so that one removal would reach all: a removed device could undo its removal, and
  trust by pairs does not need it. Its numbers in `wire.md` are reserved.
- **A direct HTTPS server on the PC**, for phones in the background: the pipe does it.
- **The public relays of iroh:** they would see who talks to whom, so the engine refuses them.
- **WebRTC and libp2p:** iroh gives what is needed with less.

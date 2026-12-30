# Homeflight threat model

Status: version 1. Licence: CC-BY-4.0.

What Homeflight protects, from whom, and what it does not. Where a protection depends on someone being honest, it says
so. Nothing here is a stronger promise than its row states; a change that makes a row weaker or stronger changes this
file first. Nobody outside the project has audited it.

`[unverified]` marks what nobody has checked yet. Numbers that are missing belonged to parts that version 1 does not
have, and are not used again. The parts are described in `architecture.md` and every byte in `wire.md`.

## 1. System in one paragraph

Each device has its own Ed25519 identity; there are no accounts. A send is an envelope: a CBOR header, a manifest
encrypted with `age::pq` to the final device's prekey and signed inside by the sender, and a body of 16 MiB chunks,
each an independent age object whose BLAKE3 is listed in the signed manifest. The envelope travels unchanged over a
direct iroh connection, through `iroh-relay`, or through the relay's HTTPS pipe. While the destination is away, it waits
on a device of a user (the sender's queue or a guardian PC). The relay (`hf-relay`, `iroh-relay`, `hf-push`, Caddy) has
no database and writes nothing of its users to disk. A server mailbox is implemented; it is off, and `hf-relay` does not
start in production with it on.

## 2. Assets

| # | Asset | Where it lives | Who must never get it |
|---|---|---|---|
| A1 | File contents | Sender, recipient, sealed envelopes in transit or held | Anyone but the sender and the final device |
| A2 | File names, sizes, types, dates, BLAKE3, sender, destination id, folder id | Inside the encrypted manifest | Same as A1 |
| A3 | Identity keys (Ed25519 per device) | `KeyVault` (Keychain `AfterFirstUnlockThisDeviceOnly`, Keystore with StrongBox, DPAPI, Keychain or Secret Service) holds the key of the file they are sealed in. On phones and tablets never in backups; on a desktop a backup of the user's home has the sealed file and, on Linux and macOS, usually the keyring too, under the login password | Anyone but the device |
| A4 | Prekeys (`age::pq`), rotated every 7 days, deleted at 14 days and 48 hours | As A3; signed public part in the card and on the recipient's guardian PCs | Private part: anyone but the device |
| A5 | Per-relay mailbox key (Ed25519) and 128-bit mailbox id| Device | Private key: anyone but the device |
| A6 | iroh node key (kept for the life of the identity, which signs it in the card) | Device | Private key: anyone but the device |
| A7 | Send tokens (128 bits per relationship) | Sender; hashes in relay RAM while the recipient is connected; delegated to own guardian PCs | Anyone outside the relationship |
| A8 | Wake tokens (`seal_hf-push(APNs/FCM token, mailbox, expiry = now + 24 h, relationship id)`) | Sender; minted by the recipient's devices and own PCs | Anyone outside the relationship; only `hf-push` can open them |
| A11 | Relationship graph (who sends to whom), presence, IP addresses, timing, sizes | Observable by relay, networks, Apple and Google, to the extent of §5 | See the metadata table (§5) |
| A12 | Service secrets: APNs key, FCM service account, `hf-push` sealed-box key, TLS key | The relay's machine, mounted only into their container as read-only Podman secrets | Anyone but the service |
| A13 | Off-server signing key for `hf-push` public keys | The operator's own computer, never on the server | Anyone but the operator |
| A14 | Per-chunk file keys kept for a resend | Sender, encrypted with `KeyVault`, until ack or expiry | Anyone but the sender |
| A15 | Send history | Each device, 30 days, with "Do not keep" | Anyone but the device owner |
| A16 | Received files on the destination's disk, Photos or Files | Recipient | Out of Homeflight's control once written there |
| A17 | Thumbnails of the list on a phone or tablet (256 px, five at most per transfer) | That device, inside the app, out of its backup | Anyone but the device owner |

## 3. Trust assumptions

- T1. The final device and its operating system are not compromised. A compromised own device is an adversary (§4,
  rows R18 and R19), not an assumption.
- T2. The relay operator is either honest (keeps everything in RAM, writes no logs with identifiers) or not.
  **Every protection that says "relay RAM" holds only for an honest operator.** A dishonest operator, or whoever
  compromises the server, can keep everything the relay sees.
- T3. age 0.13 (`age::pq`, ML-KEM-768 + X25519), Ed25519, BLAKE3, Noise XXpsk3, SPAKE2 and TLS 1.3 or QUIC are
  sound as used.
- T4. Apple and Google deliver notifications; they are not trusted with content and do not get it.
- T5. The user checks the name and the four emojis at pairing.
- T6. A contact's paired device vouches for the guardian PCs it lists in `guardians` (`wire.md` §3.5): the user
  trusts them to hold envelopes and answer card and wake-token queries for that contact only because that device
  says they belong to the same owner. A compromised paired device can list a device of its choosing; it gains
  nothing it does not already have (it can already receive what is sent to it), but the listed device then sees the
  sizes, times and destination of the holds it is given.

## 4. Adversaries

Every row has what the adversary can do, the defence, and the residual risk (what remains possible). The tests are in §6.

### R1. Relay operator, honest but curious

- **Can do:** see, on each connection: device IP addresses; connected mailboxes and their presence; on iroh, which node
  ids connect to each other; on the pipe, the recipient's mailbox, the sender's IP and a value derived from the sender's
  send token, one per relationship (a stable pseudonym: the relay knows two sends come from the same relationship, though
  not from whom), padded sizes and times; which node id belongs to each mailbox, which a device proves so that the relay
  serves it with iroh's protocol; with a `watch`, the watched mailbox, the watcher's IP (kept next to them only as a keyed
  hash) and the watcher's sealed push identity, which `hf-push` opens when the watch fires; for 30 days after a mailbox's
  last connection, that it exists and when that was;
  from the burst of small sends a device makes each time it starts, one to each paired device, which mailboxes
  belong together and when it came on;
  how much of the day's limit each mailbox has used (`wire.md` §8.11).
- **Cannot do:** read or forge contents, names or folders (E2E envelope with `age::pq`, signature inside); act as a
  man in the middle at pairing (Noise and SPAKE2 detect it); silently drop a send (the signed ack shows what is lost).
- **Defence:** end-to-end envelope; the honest operator keeps all of the above only in RAM, without logs carrying
  identifiers.
- **Residual:** the operator can follow a pair for as long as its identities last: the iroh node key does not rotate
  in version 1 (`wire.md` §3.1), and the mailbox is stable too. Who talks to whom on iroh is visible to any iroh relay.

### R2. Relay operator, dishonest

- **Can do:** everything in R1, and **keep it** (store IPs, mailbox ↔ node id links, relationship
  pseudonyms, timings) for as long as it wants. Refuse or delay service.
- **Cannot do:** read or forge contents, names or folders; obtain user keys.
- **Defence:** the same cryptographic defences as R1. Nothing in version 1 limits what a dishonest operator stores.
- **Residual:** full relationship and timing metadata of everyone using that relay, for as long as it is kept.

### R3. Whoever compromises the relay's machine

- **Can do:** everything in R2 **from the moment of the compromise** (it can start keeping what the relay sees in
  RAM), plus use the service secrets (A12):
  - send notifications to devices whose token it knows; these are **shown with a fixed app text**, never with
    server text: the NSE and the FCM receiver only show what decrypts with a key of a known device;
  - open the wake tokens that reach it from then on;
  - impersonate the relay (presence and tokens; content stays protected by the envelope).
- **Cannot do:** get files (except encrypted envelopes if the mailbox is enabled) or user keys.
- **Defence:** secrets mounted only into their container, as read-only Podman secrets; an isolated machine (no
  connections to the operator's own network, nftables, rootless Podman, read-only filesystem, `cap_drop: ALL`,
  `no-new-privileges`, SSH only from the administrators' networks); `server/deploy/RECOVERY.md`: revoke the APNs key (Apple) and the
  FCM service account, rotate the `hf-push` sealed box (apps accept two `hf-push`
  public keys during the change, announced in `/v1/capabilities` and signed with a key that **is not on the server**,
  A13), and get new TLS certificates.
- **Residual:** metadata from the compromise until recovery; spurious notifications with the fixed app text. A fresh install has seen no signed push-key list yet, so it
  accepts an old one still within its `not after` (`wire.md` §11.1): until it sees a newer list, it may seal wake
  tokens to a key rotated out after a compromise.

### R4. Network between a device and the relay

- **Can do:** see IP addresses, times and volumes.
- **Cannot do:** see content or mailboxes.
- **Defence:** TLS 1.3 or QUIC as the second layer.
- **Residual:** traffic analysis by volume and timing.

### R6. Apple and Google (notifications)

- **Can do:** see which device receives each notification, when, and its size.
- **Cannot do:** see files or who talks to whom.
- **Defence:** notification payloads are encrypted; the app shows only what decrypts with a known device key.
- **On the locked screen** a notice shows the sender's name and what kind of thing came, also where previews are
  hidden (iOS shows titles), unless the person turns Homeflight's notices off there. Names of files, texts and hosts
  go only in the body.
- **Residual:** device-level timing of wakes.

### R7. Record now, decrypt with a future quantum computer

- **Can do:** with a recording of a pairing **by code**, recover the cards and send tokens (spam, presence), not
  files. Also break whatever travels outside the envelope with classical protection: the relay connection and iroh's
  QUIC, whose key exchange is classical.
- **Cannot do:** decrypt content (`age::pq`).
- **Defence:** `age::pq` for content. Pairing by QR or link: the 256-bit psk never crosses the network.
- **Residual:** the code pairing uses SPAKE2 over the Ed25519 group and a 20-bit secret; transport metadata is
  classical.

### R8. Intercepted QR or link

- **Can do:** use the invitation before the real person does; or, if it can replace the link in transit, sit in the
  middle of two pairings (one with each side).
- **Defence:** single use, short expiry (10 min or 24 h), the name of who pairs and emojis. If used first by someone else,
  the real person sees "This invitation was already used", and the inviter sees an unexpected destination and
  removes it. Against a man in the middle, the four emojis: the joiner commits to its Noise static key in the first
  handshake message, so neither side can choose the handshake hash, and the attacker matches the emojis of its two
  sessions with probability 2^-24 per pair of sessions. An attacker who holds the psk can drop every try whose
  emojis differ, so its chance is 2^-24 times the number of sessions it gets: one invite gives one session, because
  the inviter's app stores an invite as used before it answers its first Noise message 1, whatever the relay says,
  and the joiner sends message 1 once per invite (`wire.md` §9.2 rule 4). The joiner shows emojis only after a
  transport message from the inviter has decrypted (key confirmation, `wire.md` §9.3 rule 5). Low-order X25519 keys
  are accepted by the Noise library; they give no control over the handshake hash, which hashes the messages and
  not the Diffie-Hellman results. Own-device invitations exist only as QR codes shown on screen and as
  codes, never as links, and the joiner's screen says it will become one of that person's devices.
- **Residual:** depends on the users comparing the emojis and noticing (T5); the emojis are optional in the
  interface. A stranger who scans the first-run QR of a new PC and is confirmed by the user becomes an own device of
  that PC, and of no other: version 1 has no device list (`wire.md` §3.4). Removing it there undoes this.

### R9. Guessing pairing codes

- **Can do:** one try per channel as a passive participant; an active attacker in the middle (the relay) gets two,
  one as inviter against the joiner and one as joiner against the inviter. A right guess gives the psk of one side
  only: the other side's session fails, and the emojis still stand in the way.
- **Defence:** one attempt per channel (1 in a million per side) and per-IP limits. A passive recording gives no
  offline test of the 6 digits.
- **Residual:** two in a million per attempted channel. Per-IP limits are also the only defence against someone
  taking all 1000 code nameplates, or joining each new channel as second participant, to block pairing by code.

### R10. Enumeration and spam

- **Can do:** probe mailboxes; try to connect over iroh.
- **Defence:** no directory; 128-bit send tokens; the same 404 for a missing mailbox and a bad token; presence only
  answered to token holders. On iroh, **each device accepts connections only from node ids it knows from a card**;
  others are closed in the handshake. A known node id lets you try to connect, not send.
- **Residual:** a holder of a valid send token is a contact (R24).

### R11. Using the relay as storage

- **Defence:** with the mailbox disabled, the relay stores nothing and `/v1/mailbox/…` does not exist (404); the
  container mounts no volume. Enabled: only with a send token, per-mailbox quota and a short expiry (`HOLD_TTL`).
- **Residual:** with the mailbox enabled, encrypted envelopes on the server's disk up to `HOLD_TTL`.

### R12. Denial of service

- **Defence:** limits per IP, per mailbox and for each relationship's bytes per second; 429 or
  409 before reading the body; proof of work at first registration; those per IP kept under an HMAC with a daily salt. When the
  relay has no room for more connections, one that has proved nothing gives its place to a new one, the oldest first,
  so that a few addresses that keep silent do not keep the devices out.
- **Residual:** whoever can send packets with a **forged source address** can shut that address out of the relay: the
  firewall counts the connections of each address, half-open ones included, and refuses new ones above 600, so about 5
  packets a second keep a home, or everyone behind a carrier's address, from connecting again (what is open goes on).
  Without that cap one real host could fill Caddy's memory and cut everyone, which needs no forging [by reasoning about
  conntrack, not tried]. People who share an IPv4 address also share its limits: one of them can use up the 640 watches
  of the address, and the others' sends then wait until the app is opened.
- **Residual:** whoever knows a **node id** (a contact, also one removed; anybody on the same Wi-Fi) can spend that
  device's daily limit through `iroh-relay`'s protocol, which does not ask for the send token: 220 MB, some 15 seconds.
  Its senders then get 429 until 00:00 and wait; nothing is lost, and the direct ways go on. What each mailbox sends
  that way counts too, so one spends the limit of ten devices a day at most; more need more mailboxes, each with its
  proof of work. A full cure needs each device to tell the relay who may send to it, which the relay should not know.
- **Residual:** **nothing protects the relay's line** against a large attack: its operator closes the port, the
  apps count it as "offline", and sends wait on the devices or go direct on a local network.

### R13. Wakes from a revoked contact

- **Can do:** keep waking my phone with wake tokens it already holds, until they expire.
- **Defence:** relation wake tokens last 24 h, and `hf-push` allows 20 wakes per hour per `(service, push token,
  relation)`. When the relation ends, the remover stops registering its token and sends `revoked` until it has been
  delivered once, for up to 30 days, by the direct path and then the relay pipe, and keeps the relation id ended for
  the life of the install (`wire.md` §3.5 rule 3); the contact gets no new token from my devices that are on. A
  `relation-sync` with `active = false` is final (`wire.md` §3.5 rule 4), so a delayed message cannot re-enable the
  relation. A PC of mine that was off, after every start and every reconnection to its relay, waits 60 s for
  `relation-sync` from its own devices that are online before it registers person tokens, mints, holds for persons or
  answers queries (`wire.md` §3.5 rule 7). It mints only with a `push-registration` whose `valid until` (at most 7
  days, refreshed by the phone whenever it is active) has not passed (`wire.md` §11.2 rule 6). Self wake tokens (up to
  7 days, for watches) are never given to a contact.
- **Residual:** up to 24 h of wakes (20 per hour for that relation). The limit of three rings a send is the sender's own: an accepted person
  with a changed app can make the phone sound those 20 times an hour until removed. If one of my PCs is off at revocation time and,
  when it starts, no other own device that knows the revocation is online within 60 s, it registers the relation's
  token, accepts its holds and mints for it until it talks to such a device, and at most until the
  `push-registration` it holds expires: 7 days after the phone was last active. The harm is wakes with the fixed text and junk
  holds, not content. The contact also keeps this device's node id, which does not change when a relation ends: that
  its connection is refused may still tell it that the device is on.

### R14. Tampered or reordered chunks

- **Defence:** BLAKE3 per chunk at its position in the signed manifest, plus age authentication. A failing chunk is
  never written; it is requested again (`ChunkRetry`, at most 3 times per chunk); then the transfer aborts, the
  `.partial` is deleted, the sender sees "Couldn't deliver: the data arrived damaged" and the diagnostics record it
  without names. A guardian PC or the server mailbox that delivers damaged chunks has no keys to do anything else.
- **Residual:** denial of service.

### R15. Supply chain

- **Defence:** versions pinned in `Cargo.lock`, `package-lock.json` and by hash for the actions of CI; `cargo deny` in CI
  for known faults and licences; secrets looked for with gitleaks.
- **Residual:** a compromised dependency that nobody notices. The builds are not reproducible, and there is no software
  bill of materials.

### R18. A compromised PC of mine (also as guardian PC)

Without a signed device list (`wire.md` §3.4) a compromised own PC cannot add or remove any device, and removing it
is one-sided, on each device where the user does it.

- **Can do:** it is a trusted device with its own keys: **read what is sent to it** and its folders; see sizes,
  times and **which destinations** the envelopes it holds for others go to (delivery instructions), not their
  content; mint wake tokens for my phones; use delegated send tokens to send garbage, which the destination rejects
  by signature (a contact accepts files and relation content only from the device it paired with, `wire.md` §3.5);
  hold for the person relations shared with it through `relation-sync`, with the peer's card and both send tokens
  (`wire.md` §3.5 rule 4); keep back that a send it held was delivered, so that a sender that was off sees it expire,
  but **not claim a delivery**: that needs the destination's signature over that send (`wire.md` §5.2 rule 10);
  list a device of its choosing as a guardian PC to my contacts (T6); and, as the paired
  device of a relation, **end that relation** (denial, not impersonation: no own device inherits a relation,
  `wire.md` §3.5 rule 3).
- **Defence:** the user removes it on each own device where the user does it (`wire.md` §3.4). On a paired device of
  a person relation, removing an own device that had received the relation issues a new send token for the person,
  sends it in `token-rotate`, and sends `relation-sync` and `guardians` again. It stops registering the old one
  at once; for 7 days it still accepts sender tags keyed with it (`wire.md` §3.5 rule 6). A person whose phone
  sleeps is woken, 4 times at most, to learn the new one; an iPhone or iPad is not, as only its open app can take
  it, so once the wake tokens that person holds are over their sends wait until both apps are open at the same time
  or mine sends them something. The relations it paired end and are kept ended
  (`wire.md` §3.5 rule 3); my other own
  devices stop serving a relation when they learn `active = false` (`wire.md` §3.5 rule 4); my phones ask for a new
  push token where the platform allows it. An own device that was off waits 60 s after a start for its own
  devices that are online before it registers person tokens, mints, holds for persons or answers queries
  (`wire.md` §3.5 rule 7).
- **Residual:**
  - Until the user notices and removes it, it keeps its own keys and the relations shared with it; an own device
    that is off, or a contact, keeps trusting it until the removal reaches it.
  - It keeps the raw push token of my phones (`push-registration`). It can mint relation tokens for any relation
    id; `hf-push` limits it to 60 wakes per hour per push token, with the fixed app text. On Android the phone gets
    a new token after the removal; on iOS, where the app cannot ask for one, this lasts until the token changes (for
    example a reinstall). The same 60 per hour are shared by every holder of that push token, so the removed PC (or
    three contacts together) can use them up and delay real wakes for that phone for up to an hour at a time.
  - Token rotation waits for the paired device of each relation: while it is off, the removed device can still use
    the old tokens of that relation (`wire.md` §3.5 rule 6). Once it is on, the relay serves the old token no more;
    a person who is away meanwhile cannot send to it through the relay until they hear of the new one.
  - Only the device where the user removes it rotates; the relations paired by another own device keep their
    token until the user removes it there too.

### R19. Stolen device

- **Can do:** with a phone stolen while on and locked, keys stay available to the system (`AfterFirstUnlock`).
  Received files in Photos or Files are outside Homeflight.
- **Defence:** on a phone keys are `ThisDeviceOnly` and never leave the device; on a desktop see A3. The user removes
  it on each of their other devices, as version 1 has no list that spreads a removal (`wire.md` §3.4): each deletes
  the pair, stops serving the token it had issued to it and tells it (`revoked`, `wire.md` §3.5 rule 3). The prekey
  is not rotated: the removed device only had its public half. If the removed device is a PC, the tokens of the
  person relations it had received rotate (`wire.md` §3.5 rule 6).
- **Residual:** **the protection is the operating system's encryption, not Homeflight's**. Each own device where the
  user has not removed it goes on trusting it. The people it was paired with do too: nobody else can end those
  relations, so each of them has to remove it. A thief who extracts its keys is not stopped by the `revoked` it gets,
  which only the app obeys. The raw push token residual of R18 applies too.

### R21. Network attacker on the local network

iroh on the local network is QUIC with a known node id, as in R4.

The local search (`wire.md` §6.5) adds what follows. Read from the code, not measured.

- **Can see:** the iroh node id of every Homeflight device on the network, announced in clear with its IP addresses
  and UDP ports. The node id is stable, so the same device is recognised on another network and on another day.
  Not its name, its card, its relay or who it is paired with.
- **Can do:** announce a node id it saw with an address of its own. A device paired with that id then tries that
  address, which tells the announcer that a device paired with it is here; the handshake fails (`wire.md` §6.2
  rule 2) and nothing is sent. It can also say, in a paired id's name, a goodbye or other addresses, and so delay
  the direct path until the true owner is heard again; the relay path is not touched.
- **Defence:** only names in a card held of a paired device are kept, every table is bounded, questions go by the
  clock and never in answer to a packet, and a one-shot question is answered only to the asker's own network, once
  a second (`wire.md` §6.5 rules 3 to 5).
- **Residual:** presence and the stable id are public on every local network the device joins. Version 1 has no
  setting that turns the local search off.

### R22. Stale prekey and resend

Not an attacker: it bounds how long held envelopes stay decryptable. An envelope may wait only if
`prekey age at sealing + maximum wait (7 days) ≤ 14 days`; otherwise its wait is shortened and the sender is told. A resent manifest (a repeated `transfer_id`) is accepted only with a resend number the receiver
asked for in its own `ResendRequest`; a sender acts on a `ResendRequest` only for a pending transfer, from its
recipient, for a newer prekey, and a bounded number of times. Other rejections: a `(sender, transfer_id)` already
seen in 30 days; `created` more than 48 h in the future; `expires` more than 48 h in the past; `expires` later than
14 days after the prekey's creation or more than 7 days after `created`; any signature that does not verify.

### R23. What the pipe tells of the sender

The pipe does **not** give full sealed sender: the relay sees the sender's IP and a value derived from the send token (R1). What holds is
that a normal pipe send carries no data of the sender's mailbox. Acknowledgements say in clear
nothing about the transfer they answer (`wire.md` §4.1, key 7 reserved), so an ack sent back through the pipe does
not link the two mailboxes either, beyond what its timing tells an operator who looks. The relay sees a value derived
from the send token, never the token itself, so it cannot forge the sender tag.

### R24. Malicious contact

A person the user invited, or who invited the user, holding a valid send token and wake tokens for the user's
devices.

- **Can do:** send to the user's inbox or to the one folder granted by a folder invitation; ask whether the user's device
  is connected, and with it how much is left of the relay's limit for today; learn the cards of the user's guardian PCs
  (`guardians`); wake the user's phones within the wake-token limits (20 per hour); learn what the exchanged card
  contains (platform, `features`, `wake`, `nse_budget`, relay and mailbox); learn the IP of a device it connects to
  directly; send hostile file names and contents; fill a guardian PC of the user with envelopes up to its limits.
- **Cannot do:** read anything of the user's (nobody can read); choose a folder (the sender only sends a
  `folder_id`, the receiver decides); write outside its inbox or granted folder.
- **Defence:** the first send from a person who was not invited by the user waits for a yes; remove the person (R13);
  names are made safe in one place, which is fuzzed; the files are written under a partial name and renamed once every
  chunk verifies; mark of the web on Windows and quarantine on macOS; nothing is unpacked, and no file that can run is
  opened; the free space is looked at first; a guardian PC keeps 10 GiB and 7 days at most, 32 envelopes of one person,
  and leaves 1 GiB free.
- **Residual:** presence, IP and card contents are visible to every contact.

### R25. Modified client

The code and the protocol are open; anyone can build a compatible client.

- **Can do:** register many mailboxes, within the limits per IP and with a proof of work each; lie in its own card,
  which only affects deliveries to itself; send malformed CBOR, unknown `kind`s or critical fields.
- **Cannot do:** make another client accept a forged, replayed or unsigned envelope.
- **Defence:** decoders with limits, fuzzed; unknown non-critical CBOR fields ignored, unknown critical fields and
  unknown `kind`s answered with "not supported"; proof-of-work parameters capped by the client; all envelope and
  manifest checks of R14 and R22.
- **Residual:** a modified client can show its own user false promises.

## 5. Metadata and deletion

Every row says where the datum is and for how long. **Every row that says "relay RAM"
assumes an honest operator**: a dishonest operator, or whoever compromises the server, can keep it (R2, R3).

| Datum | Where | How long |
|---|---|---|
| IP of each connection | RAM of the relay, of `iroh-relay` and of Caddy | **In clear for as long as the connection lasts**; for limits, only a keyed hash of it, whose key changes every day: about 1 h (rates), 24 h (quota and charged chunks) or as long as a `watch` (7 days at most). No log holds it (see "Server logs") |
| Registered mailboxes: id, public key and time of the last connection | Relay RAM | **30 days after the last connection** (`mailbox_ttl_secs`), not only while connected; less if the relay restarts or its table is full |
| Presence and hashes of the registered send tokens | Relay RAM | While connected |
| Value derived from the send token of each pipe send (pseudonym of the relationship) | Relay RAM | For the duration of the send |
| `watch`: watched mailbox, hash of its send token, keyed hash of the watcher's IP, and its sealed push identity (a self wake token, which `hf-push` opens when the watch fires) | Relay RAM | 7 days at most; lost on restart |
| Wake tokens | Relation tokens at the sender; self tokens only in a watch; `hf-push` opens them for each wake and does not keep them | 24 h (relation), 7 days at most (self) |
| A hash of the push token (and of the relationship), with the times of its latest pushes, for the limits per hour | RAM of `hf-push` | 1 h after the latest push, and up to a minute more; each time goes when it stops counting, and all is lost on restart |
| iroh node pairs (who connects to whom) and their IPs | RAM of the relay | For the duration of the connection. **The ids are stable, and the relay knows the mailbox of each** |
| Node ids proven on the live connection, each with its mailbox, which pays for what iroh's protocol carries to it | Relay RAM | While connected, by either way, and 10 minutes after. Serving only these stops who only knows the URL, not who registers a mailbox |
| Quota counters and `(transfer_id, chunk)` already charged | Relay RAM, per mailbox and IP | 1 day (counters); 24 h (charged chunks) |
| Server logs | The server's journal | 7 days, 200 MB at most. Caddy keeps only the time and status of each request that ends in 5xx (T-LOG-1); `hf-relay` and `hf-push`, errors and counts without identifiers; `iroh-relay`, warnings without addresses or node ids [by reading its source, not by running it] |
| Server mailbox (if enabled) | Server disk, encrypted | Until ack; 24 h at most (configurable, `HOLD_TTL`) |
| Envelopes on a guardian PC | User's disk | Until ack; 7 days; 10 GiB |
| Receipts on a guardian PC: who sent, the transfer id and what the destination signed to it on delivery (both already known to the guardian, and the sender gets no more than the destination's own `ack` says) | User's disk, in clear (`owed.json`) | Until the sender confirms it, not only until it goes; one hour past the hold's time at most; 32 for each sender, 256 in all. Removing the sender or the destination, on this PC or, for a person, on the phone that shares them once this PC hears of it, deletes it |
| On a sender, the `cancel` it owes its own guardians of each send to a device the user removed: which guardian and the transfer id | User's disk, in clear (`owed.json`) | Until it goes to the guardian; 7 days at most. Removing the guardian deletes it. Until the guardian hears it, or the user removes the device there too, it may still deliver |
| On a sender, the `ack` it owes its guardians: which guardian, the transfer id, the manifest hash and the destination | User's disk, in clear (`owed.json`) | Until it goes to the guardian; 7 days at most. Removing the guardian or the destination deletes it, and the guardian then keeps what it holds until the destination's `ack` or its time |
| File keys for a resend | Sender, encrypted with `KeyVault` | Until ack or expiry |
| Send history | Each device | 30 days, with "Do not keep" |
| Thumbnails of the list; no other copy is kept | Each phone and tablet, in the app's own folder, not in the backup | As long as their row, 30 days at most. A photo deleted or hidden in the gallery can still be recognised in them. Emptied at once when "Remember what I sent and received" is turned off; those of a device or person go when it is removed |

Also one line an hour in the relay's log with the bytes it forwarded (pipe, control), without identifiers, and on
each device local counters of direct and relayed bytes in the diagnostics, never sent anywhere.

## 6. Tests

What the tests check of the rows above, and where. What has no test: that the relay and `iroh-relay` write no
identifiers in their logs, the notices as a phone shows them, and the pairing protocol as a formal model.

| Id | Checks | Where |
|---|---|---|
| T-CHUNK-1 | A chunk is taken only if its BLAKE3 is that of its place in the signed manifest and age opens it | `crates/hf-crypto/tests/envelope_vectors.rs` `chunk_hash_mismatch_is_refused_and_can_be_retried`; `crates/hf-crypto/tests/envelope_rejects.rs` |
| T-ENV-1 | What the sealer writes is opened by another implementation of age; the signature is inside the encryption | `crates/hf-crypto/tests/envelope_seal.rs` `rage_decrypts_what_the_sealer_writes` (ignored, needs `rage`); `tools/vectorgen/check.py` opens the vectors with `age` and `rage` |
| T-FUZZ-1 | The decoders take any input without panicking | `fuzz/fuzz_targets/` |
| T-HOLD-1 | A guardian PC deletes only on the word of the sender or of the target, and keeps its instructions sealed | `crates/hf-core/tests/guardian_deliver.rs` `an_ack_from_a_third_device_is_ignored`; `crates/hf-core/tests/guardian_store.rs` `the_instructions_on_disk_are_sealed`; `crates/hf-proto/tests/holder.rs` `holder_checks_the_instructions_against_the_head` |
| T-IROH-1 | An iroh connection from a node id not known from a card is closed in the handshake | `crates/hf-transport-iroh/tests/transfer.rs` `unknown_node_id_is_refused_before_any_object` |
| T-LOG-1 | The relay, `iroh-relay` and Caddy write no identifiers (IP, mailbox, token, node id) to stdout or disk under a normal and an error workload | `server/hf-push/tests/logs.rs` `logs_hold_no_body_and_no_token`; `server/deploy/logs-test.sh` for Caddy, by hand after a change; the relay and `iroh-relay` are not covered |
| T-MBX-1 | With `mailbox.enabled = false`, `/v1/mailbox/…` answers 404 | `server/hf-relay/tests/mailbox_store.rs` `disabled_every_route_is_404_with_an_empty_body`, `server/hf-relay/tests/http.rs` `the_server_mailbox_is_off_by_default_and_env_overrides_apply` |
| T-MBX-2 | With the mailbox enabled: token required, per-mailbox quota, deletion at ack and at `HOLD_TTL` | `server/hf-relay/tests/mailbox_store.rs` `enabled_a_transfer_goes_in_while_offline_and_comes_out_to_its_owner`, `objects_are_deleted_after_hold_ttl_and_with_their_mailbox` |
| T-PAIR-2 | The secret of a link is only in its fragment | `crates/hf-proto/tests/pairing.rs` `invite_link_round_trips` (no test looks for it in the channel) |
| T-PAIR-3 | An invitation works once and expires | `crates/hf-crypto/tests/pairing.rs` `a_used_invite_starts_no_session`; `crates/hf-pairing/tests/attacks.rs` `used_invite_is_refused`; `crates/hf-pairing/tests/invites.rs` `an_expired_invite_is_not_resumed`, `a_link_is_never_answered_twice` |
| T-PAIR-4 | A pairing channel accepts one attempt; per-IP limits apply | `crates/hf-pairing/tests/attacks.rs` `wrong_code_fails_with_one_attempt`, `second_joiner_gets_no_answer`; `server/hf-relay/tests/pair.rs` `allocations_are_limited_per_ip_and_in_total` |
| T-PAIR-5 | Someone in the middle is found out; the joiner cannot change its key after committing to it; a link never adds an own device | `crates/hf-pairing/tests/attacks.rs` `someone_in_the_middle_with_the_psk`, `own_invite_from_a_link_and_expired_invites_are_refused`; `crates/hf-crypto/tests/pairing_rejects.rs` `joiner_cannot_swap_its_static_key_after_committing` |
| T-PERM-1 | A person's first send waits for a yes, and a person writes only where it was granted | `crates/hf-core/tests/persons_permissions.rs` `the_first_send_waits_and_fetches_no_chunk`, `a_person_cannot_write_outside_the_granted_folder` |
| T-PREKEY-1 | No envelope outlives the prekey it is sealed to | `crates/hf-crypto/tests/prekeys.rs` `a_sender_may_wait_the_whole_week_only_while_the_prekey_is_young`; `crates/hf-crypto/tests/envelope_rejects.rs` `sealer_refuses_times_a_receiver_refuses` |
| T-PROTO-1 | Unknown non-critical CBOR fields ignored; unknown critical fields and unknown `kind` answered "not supported" | `crates/hf-proto/tests/rules.rs` `unknown_noncritical_key_is_ignored_and_kept`, `unknown_critical_key_is_rejected`, `crates/hf-proto/tests/control_rules.rs`, `crates/hf-proto/tests/identity_rules.rs` |
| T-PUSH-2 | Apps accept two `hf-push` public keys during rotation only when signed by the off-server key | `server/hf-push/tests/push.rs` `both_key_ids_work_while_a_key_rotates` |
| T-QUOTA-4 | The day's limit holds, also for those who share an address | `server/hf-relay/tests/quota.rs` `the_free_quota_spent_is_429_with_the_reset_and_the_status`, `who_shares_an_ipv4_address_has_the_quota_of_ten_mailboxes_together` |
| T-RECV-1 | A received name never leaves the folder | `crates/hf-core/src/partial/`; `fuzz/fuzz_targets/file_name.rs` |
| T-RECV-2 | Nothing is left of a transfer that fails, and nothing is overwritten | `desktop/hf-cli/tests/receive_files.rs` `failed_transfer_leaves_no_partial_nor_staging_folder`; `desktop/hf-cli/tests/receive_names.rs` `receive_never_overwrites_and_keeps_partials_private` |
| T-RECV-3 | A received file is marked as come from outside (Windows, macOS) | `crates/hf-core/tests/origin_mark.rs` `a_received_file_has_zone_3`, `a_received_file_is_quarantined` |
| T-RELAY-1 | A missing mailbox and a bad token produce the same 404; presence only for token holders | `server/hf-relay/tests/presence.rs` `a_wrong_token_or_an_offline_mailbox_is_404`, `server/hf-relay/tests/queries.rs` `a_bad_token_an_offline_or_unknown_mailbox_or_a_bad_query_string_is_404`, `server/hf-relay/tests/hardening.rs` `an_unsigned_request_cannot_tell_a_registered_mailbox_from_an_unknown_one` |
| T-RELAY-2 | A request is refused before its body is read | `server/hf-relay/tests/pipe.rs` `a_put_without_a_get_is_409`, `too_large_is_413_before_the_body`; `server/hf-relay/tests/http.rs` `the_ip_limit_answers_429_with_a_relay_error`; `server/hf-relay/tests/refusals.rs` `a_body_that_never_arrives_is_refused_and_mailbox_caps_come_before_the_body` |
| T-RELAY-3 | Proof of work is required only at first registration: a known mailbox reconnects without a new proof of work, and a forgotten mailbox needs a proof of work again | `server/hf-relay/tests/live.rs` `pow_registration_welcomes_and_the_challenge_has_the_wire_shape`, `a_new_connection_replaces_the_old_one`, `reconnect_of_a_forgotten_mailbox_needs_pow`, `unknown_mailbox_without_registration_is_pow_required` |
| T-RELAY-4 | With every place taken, silent connections give theirs to devices, the oldest first, and a proven device keeps its own | `server/hf-relay/tests/places.rs` `silent_connections_give_their_places_to_devices_the_oldest_first`, `pairing_loses_its_place_only_after_the_silent_and_never_to_an_address_over_its_limit` |
| T-RELAY-5 | By `iroh-relay`'s protocol a mailbox sends ten times a limit a day at most, and a node id holds two connections at most | `server/hf-relay/tests/iroh_relay.rs` `who_sends_pays_too_ten_times_a_limit_and_then_only_enough_to_find_each_other`, `a_node_id_has_two_connections_at_most` |
| T-RESEND-1 | A resent manifest is signed again and goes only to the same device, from the same files | `crates/hf-crypto/tests/envelope_seal.rs` `resend_to_a_newer_prekey`, `resend_only_to_the_addressee_and_from_the_same_files` |
| T-REVOKE-1 | Who is removed is told, and its sends end | `crates/hf-core/tests/own_remove.rs` `an_own_device_removed_while_off_is_told_and_its_sends_end`; `crates/hf-core/tests/persons_remove.rs` |
| T-ROTATE-1 | Removing a PC changes the send tokens it knew | `crates/hf-core/tests/token_rotate.rs` `removing_a_pc_rotates_the_tokens_of_shared_relations` |
| T-TLS-1 | A certificate that is not trusted is refused, and so is a plain address | `crates/hf-transport-relay/tests/tls.rs` `a_certificate_that_is_not_pinned_is_refused`, `plain_urls_need_dev`; `server/deploy/smoke.sh` looks that TLS 1.2 is refused |
| T-WAKE-1 | `hf-push` rejects expired wake tokens, tokens minted more than 60 s in the future, relation tokens used without their mailbox or for another one, self tokens used for a wake, more than 20 wakes per hour per `(service, push token, relation)` and more than 60 per hour per `(service, push token)` | `server/hf-push/tests/push.rs` `refusals_give_their_outcome_and_no_push`, `a_replayed_token_and_a_push_token_each_have_their_limit`, `crates/hf-crypto/tests/push.rs` `outcomes_of_the_vectors` |
| T-WAKE-2 | A PC waits for its own devices before it serves a person it was told of, and an ended relation stays ended | `crates/hf-core/tests/relation_sync.rs` `a_pc_waits_for_its_devices_before_registering_shared_tokens`, `a_pc_off_during_the_end_learns_it`; `crates/hf-identity/tests/tokens.rs` `a_tombstoned_relation_is_never_served`, `a_desktop_mints_only_with_an_unexpired_push_registration_of_at_most_7_days` |
| T-WATCH-1 | A watch fires after more than 24 h with its self wake token (up to 7 days); a watch whose push is rate limited or fails at the provider is kept and retried; at the global cap the source IP with most watches loses its oldest; a re-posted watch replaces itself; a pair watch survives a channel with one participant | `server/hf-relay/tests/watch_wake.rs` `a_watch_is_accepted_clamped_and_fires_when_the_mailbox_registers_the_token`, `rate_limited_and_provider_errors_keep_the_watch_and_retry_every_ten_minutes`, `watch_limits_are_16_per_token_hash_and_the_same_watch_replaces_itself`, `a_full_table_evicts_from_the_ip_with_most_watches_and_never_for_its_own_ip` |

# Homeflight wire format, version 1

Status: version 1, in use. Licence: CC-BY-4.0, see `LICENSE-CC-BY-4.0` at the repository root.

This document is normative. It specifies every byte Homeflight puts on the wire or on disk for another device to
read. `spec/architecture.md` explains the parts and why they are so. The CDDL schema
is in `spec/cddl/`; the files form one schema and are read together in this order: `common`, `identity`,
`envelope`, `control`, `pairing`, `relay`, `push`. Where the prose and the CDDL disagree, the prose wins and the
CDDL is a bug.

The threat model is in `spec/threat-model.md`. Test vectors are in `spec/vectors/`. Sections, keys, types and
numbers marked "reserved" belonged to drafts of version 1: they are not used and MUST NOT be given another meaning.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT, RECOMMENDED, MAY and OPTIONAL are
to be read as described in RFC 2119 and RFC 8174 when, and only when, they appear in all capitals.

## 1. Building blocks

Homeflight uses only the primitives of the table below. §16 gives the reasons of some choices.

| Name | Used for | Reference |
|---|---|---|
| Ed25519 | Every signature: identity, mailbox keys, push key list | RFC 8032, pure Ed25519 (not Ed25519ctx or Ed25519ph) |
| age v1, binary format | Manifest, chunks, holder instructions, wake tokens | age-encryption.org/v1, as implemented by the `age` crate 0.13 |
| `age::pq` recipient | Prekeys (ML-KEM-768 + X25519 hybrid) | `age` 0.13 |
| age X25519 recipient | The sealed box of `hf-push` | age-encryption.org/v1 |
| BLAKE3 | Hashes, key derivation (`derive_key`), MACs (`keyed_hash`) | BLAKE3 specification |
| Noise | Pairing channel, `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s` (BLAKE2s is used only inside Noise, where `snow` supports it; it is never used elsewhere) | Noise Protocol Framework rev. 34 |
| SPAKE2 | Turning the 6 secret digits of a pairing code into the Noise psk | `spake2` crate 0.4, Ed25519 group |
| Argon2id | Proof of work when a mailbox is first registered | RFC 9106 |
| Padmé | Padding of the body and of the manifest | Nikitin et al., "Reducing Metadata Leakage from Encrypted Files and Communication with PURBs", 2019 |
| CBOR | Every structure | RFC 8949 |
| CDDL | Schema | RFC 8610 |
| SHA-256 | Only for TLS key fingerprints | FIPS 180-4 |

## 2. Encoding rules

### 2.1 CBOR

1. Every structure is CBOR (RFC 8949) in the core deterministic encoding of RFC 8949 §4.2.1: definite lengths,
   shortest argument heads, and map keys sorted by the bytewise order of their encodings. Encoders MUST produce it.
   Decoders MUST reject any item that is not in that encoding, and MUST reject indefinite-length items, tags,
   floating point numbers and duplicate map keys. Because keys must be strictly increasing, a duplicate is detected
   by comparing each key with the previous one, in constant memory. The only simple values allowed are `false`
   (`f4`), `true` (`f5`) and `null` (`f6`); decoders MUST reject `undefined` (`f7`), the unassigned values `e0` to
   `f3` and every two-byte simple value (`f8 xx`), also inside skipped values (rule 3). Version 1 uses no `null`; it
   is allowed so that a later version may put it in a key a version 1 decoder skips.
2. A map MUST NOT have more than 64 entries; an array MUST NOT have more elements than the schema allows, and never
   more than 16384.
3. Every rule of this section and of §13 (encoding, depth, sizes, counts) applies also inside values a decoder skips
   because it does not know or does not use them.
4. An item carried inside a byte string (`bstr .cbor`, for example the body of a `signed<T>`, a card inside hold
   instructions, a prekey inside a card) is decoded with the nesting depth left at that point, and its depth counts
   towards the limit of 16 (§13). At most 4 such embeddings are nested inside one another.
5. A `time` MUST be below 2^40. Every sum, product or comparison over sizes, counts and times (for example
   `prekey_created + 14 days`, the sum of file sizes) MUST use checked arithmetic, and an overflow MUST make the
   message invalid.
6. Maps that the schema calls extensible (those whose CDDL ends in `ext`) use unsigned integer keys. Field names in
   this document are descriptive; only the integer key is on the wire.
7. Integers in the schema are unsigned unless stated. Times are `time`: whole seconds since the Unix epoch, UTC.
8. Text strings MUST be valid UTF-8. Decoders MUST reject invalid UTF-8.
9. Where the schema gives a size range, a decoder MUST reject a value outside it before allocating memory for it.
10. Base64url means RFC 4648 §5 without padding. Hex means lowercase hexadecimal.

### 2.2 Unknown and critical fields (versioning rule)

1. A decoder MUST ignore a key it does not know in an extensible map, unless that key is listed in the map's key
   `0` (`crit`).
2. Key `0`, when present, is an array of keys. If any key in it is not known to the decoder, the decoder MUST reject
   the whole message (error `critical-unknown`, §12). A key listed in `crit` that the decoder knows is accepted. Keys
   defined in version 1 MUST NOT be listed in `crit`; version 1 decoders know them all. That rule binds encoders
   only: a decoder MUST accept a message whose `crit` lists a version-1 key, as it does any known key. `crit` exists
   so that a later version can add a field older decoders must not ignore. Only maps whose schema has key 0 can carry
   critical extensions; a later version that needs one in another map adds it in the nearest enclosing map that has
   key 0. An empty `crit` is malformed (error `bad-request`): a message without critical keys omits key 0.
3. A required field that is missing, or a known field with the wrong type, MUST make the decoder reject the message.
4. An unknown value in a closed enumerated field (for example a `payload-kind` not listed here) makes the field
   unknown: the decoder MUST reject the message if the field is required, and MUST ignore the field if it is
   optional. Exception: the card's `platform` and `wake` (§3.3), the decline and cancel reasons (§7.2) and the
   error code (§12) are open enumerations; an unknown value is kept as the number received and encoded back the
   same. A receiver shows an unknown `platform` as "other", treats an unknown `wake` as no wake (it cannot be
   woken), and shows an unknown reason or error code as "other reason". Enumerations whose value decides
   something about security (payload kinds, control types, list actions, relation types, the service of a wake
   token and `suite`) stay closed. Section 7.3 says how a receiver answers an unknown payload kind or control
   type.
5. In each message table below, the column "Check" marks the fields whose meaning is security relevant: a decoder that
   cannot validate them MUST reject the message instead of skipping them. All other fields MAY be ignored by a
   decoder that does not use them (for example a relay that never reads a card's name).
6. Arrays never carry unknown elements: their element type is fixed by the schema.

### 2.3 Signatures and the exact bytes signed

1. A signed structure is `signed<T> = [ body: bstr .cbor T, sig: bstr .size 64 ]`. The body is carried as a byte
   string holding the exact encoded bytes of `T`.
2. The signed message is `D || 0x00 || body`, where `D` is the ASCII domain string of that structure (registry in
   §14) and `body` is the content of the byte string, as received. Verifiers MUST NOT re-encode `T`.
3. Structures signed without a `signed<T>` wrapper (owner requests, live hello) define a "to be signed"
   array (`*-tbs` in the CDDL). The signed message is `D || 0x00 || cbor(tbs)` where `cbor(tbs)` uses
   the deterministic encoding of §2.1. Both sides build the array from the values they hold; it is never sent. The
   pairing binding (§9.5) signs raw bytes instead: `h` followed by the role byte (§14).
4. Verifiers MUST use strict Ed25519 verification: reject a non-canonical `S`, a public key or `R` of small order,
   and a public key or `R` that is not the canonical encoding of its point (`y >= p`, or the sign bit set with
   `x = 0`). `ed25519-dalek` 3.0 `verify_strict` does all of this except the canonical check of the public key,
   which a verifier using it adds by re-encoding the decoded key and comparing the bytes.
5. The hash of a signed structure, when one is needed (manifest hash, list operation hash), is
   `BLAKE3-256(body || sig)`: the content of the body byte string followed by the 64 signature bytes. It does not
   depend on how the outer array is encoded.

### 2.4 Key derivation and MACs

1. Every derived key and every derived identifier uses BLAKE3 `derive_key(context, key_material)` with a context
   string from §14. The output length is 32 bytes unless a shorter prefix is stated.
2. Every MAC is BLAKE3 `keyed_hash(key, message)` with a 32-byte key obtained by `derive_key`. MACs and hashes MUST
   be compared in constant time.

### 2.5 Random values

Every identifier called random (transfer ids, relation ids, folder ids, send tokens, nameplates, psks, nonces) MUST
come from the operating system's cryptographically secure generator, with the full stated length.

## 3. Identities

### 3.1 Keys held by a device

| Key | Algorithm | Lifetime | Use |
|---|---|---|---|
| Identity | Ed25519 | Life of the device's install | Signs the card, the prekeys, list operations, manifests, holder instructions, the pairing binding |
| Prekey | `age::pq` (ML-KEM-768 + X25519) | Created every 7 days, private key deleted 14 days and 48 hours after creation | Recipient of every envelope addressed to the device |
| Mailbox key | Ed25519, one per relay | Stable per relay | Authenticates the device to that relay (§8) |
| iroh node key | Ed25519 | Life of the identity | iroh connections (§6.2) |
| Pairing static key | X25519 | One pairing session | Noise static key (§9.4) |

Private keys MUST be kept in a file sealed with a master key that only the platform's key store holds,
and MUST NOT be exported. On phones and tablets neither goes into a backup. On a desktop the sealed file is an
ordinary file of the user's home, and a backup copies it; on Linux and macOS the keyring that holds its master key
is usually in the same backup, protected by the login password only.

`device-id = derive_key("homeflight 2026-12-13 device id", identity_pk)[0..16]`. It is the opaque recipient id in
manifests and the `for` parameter of relay queries.

### 3.2 Prekey

`signed-prekey = signed<prekey>`, domain `homeflight/v1/prekey`, signed by the identity key.

| Key | Field | Type | Check | Meaning |
|---|---|---|---|---|
| 1 | identity | ed25519-pk | yes | The signer; MUST equal the card's identity |
| 2 | created | time | yes | Creation time; it also identifies the prekey in envelope headers |
| 3 | recipient | tstr | yes | The `age::pq` recipient in its canonical `age` 0.13 string form |

Rules:
1. A device MUST create a new prekey when its newest prekey is 7 days old, and MUST delete a prekey's private key 14
   days and 48 hours after its `created`, except that of its newest prekey, which it keeps until it has another. Two
   prekeys of one device MUST NOT have the same `created`.
2. A device MUST keep every prekey private key until then: an envelope sealed to it may expire 14 days after its
   `created`, and is still accepted 48 hours later (§4.6 step 6).
3. A verifier MUST reject a prekey whose `created` is more than 48 hours in the future, or whose `recipient` does
   not parse as an `age::pq` recipient.

### 3.3 Device card

`signed-card = signed<card>`, domain `homeflight/v1/card`, signed by the identity key. The card is what pairing
exchanges and what `card-update` refreshes. It is never sent to a relay in clear.

| Key | Field | Type | Check | Meaning |
|---|---|---|---|---|
| 1 | identity | ed25519-pk | yes | Identity key; MUST equal the signer |
| 2 | seq | uint | yes | Increases by at least 1 with every new card of this identity |
| 3 | name | tstr 1..64 | | Device name chosen by the user |
| 4 | platform | uint | | 1 Linux, 2 Windows, 3 macOS, 4 iOS, 5 iPadOS, 6 Android; any other value is kept and shown as "other" |
| 5 | features | [uint] | | What the device handles (below) |
| 6 | wake | uint | | 0 none, 1 APNs, 2 FCM; any other value is kept and means no wake (the device cannot be woken) |
| 7 | nse_budget | uint | | Largest transfer, in bytes, the device downloads while asleep; 0 if none |
| 8 | prekey | signed-prekey | yes | Current prekey; its identity MUST equal key 1 |
| 9 | iroh | map | yes | `{1: node id, 2: created}` |
| 10 | relays | [1..4 map] | yes | `{1: relay origin, 2: mailbox id, 3: mailbox key}` per relay it listens on |
| 11 | guardian | map | | Present if the device holds envelopes for others: `{1: max bytes, 2: max hold seconds}`. The guardian keeps key 1 no larger than its current free space, and issues a new card when that changes, so that senders do not plan a hold it must refuse |
| 12 | (reserved) | | | Never used again; a receiver treats it as any unknown key |
| 13 | issued | time | | When the card was signed |

Features: `1` file payloads (kind 1), `2` control payloads (kind 2), `3` notes (kind 3), `16` guardian, `17` reserved
(never used), `18` iroh, `19` receives in the background,
`20` Android tablet: its `platform` stays 6, and it is only shown as a tablet. A sender MUST NOT send a payload kind the card does not list.
Unknown feature numbers MUST be ignored.

Rules:
1. A receiver of a card MUST verify the signature, that key 8 is a valid prekey of the same identity, and that the
   identity is the one it already knows for that device (pairing pins it).
2. A receiver MUST keep the card with the highest `seq` and MUST ignore a card whose `seq` is not greater than the
   one it holds.
3. (reserved)
4. Version 1 keeps the iroh node id for the life of the identity. A device MUST accept connections from a peer's node
   id in its newest card, and from the previous node id for 48 hours after it learnt the newer card.
5. Key 3 of a newer card renames an own device where it is shown. A person's device MUST go on being shown under the
   name it had when the user paired with it, or the one the user gave it: a new one could be that of someone else.

### 3.4 (reserved)

Version 1 has no device list. Two devices trust each other because they were paired (§9); each stores the other's
card and the send token the other issued to it. Removing a device deletes that pair on the device where the user
does it, which stops registering the token it had issued to the removed device (§8.2 rule 3). Removal is one-sided: the
user does it on each device. The removed device is told by `revoked` (§3.5 rule 3). Nothing else changes: the
prekey is not rotated, as the removed device only had its public half.

### 3.5 Person relations

1. A person relation is one pairing of kind 2 or 3 (§9.2) between two devices; it belongs to those two devices.
   Each side stores the other's card, the two send tokens and the relation id. On the invited side of a folder
   invite it stores nothing more; on the inviter's side it stores the grant (the inbox or one folder).
2. Permissions: a person's device MUST NOT send kind 1 except to the inbox or the granted folder, and MAY send
   kind 3; it never reads anything. The first kind-1 or kind-3 envelope from a person MUST wait for the user's
   answer; a refusal is a `decline` (reason 1) of that envelope alone. However many there are, a refusal MUST NOT
   end the relation: only the user does (rule 3), and the next envelope waits for an answer again.
3. Ending: either side MAY remove the other. The remover MUST stop registering the tokens it issued to that
   person, MUST keep the relation id as ended for the life of the install (nothing with that id is accepted
   again), MUST send a `cancel` for each send to it that has not ended to the peer, its guardians and the mailbox
   (§5.2 rule 5), and sends `revoked` (type 10): by the direct path or the relay, until it has been delivered once, for
   up to 30 days, as the peer may be off: 30 seconds after the first try, then doubling up to one hour. It keeps
   what it needs to say so for the last 64 relations it ended. The receiver of `revoked`, signed by the peer of that
   relation, MUST mark it ended and show it; it drops the wake tokens and the `guardians` list it held of that peer
   and shares the end as rule 4 says; from then on it takes of that peer nothing but the answers of rule 2 and
   `revoked`: no files, notes or wakes. Pairing again makes a new relation id. An own device that is removed is told the
   same way, with the relation id of its pairing; it then takes nothing more from the remover. An older version
   ignores a `revoked` from an own device.
4. `relation-sync` (type 15), own device → own desktops: the paired device MUST share the relation (peer card,
   both tokens, grant, `active`, counter, `accepted`) with every device paired with it as own whose card's
   `platform` is not a phone or tablet (4, 5 or 6), so that they can hold for it and mint wake tokens for the phone
   toward that person. It shares it from the pairing on.
   - Counter: the counter of a change (a new card of the peer, a new token in either direction, `accepted`, the
     end) is the higher of the last one + 1 and the current Unix time, so that a device restored from a backup
     catches up.
   - End: `active = false` is final and wins whatever its counter; it is sent with both tokens as 16 zero bytes
     and no grant. Otherwise the highest counter wins and a lower or equal one changes nothing.
   - `accepted` (key 10) is `true` once this user takes the person's sends without being asked (rule 2) and is
     left out otherwise; `false` is not a value of it. Absent means not accepted: the own device then MUST NOT ask
     that person for anything, mint for them or hold for them until a later `relation-sync` says accepted, and the
     paired device MUST send it again when the person is accepted.
   - The receiver MUST answer with `ack` (type 1: the envelope's transfer id and manifest hash) once it has saved
     what it was told, or when it already holds that counter or a higher one. The sender sends the same counter
     again, in a new envelope, until the `ack` of the newest envelope it sent comes: 30 seconds after the first,
     then doubling up to one hour, and no sooner than 60 seconds after that desktop was last heard. It sends
     everything again once a day.
   - A device MUST accept it only from a device paired with it as own, and MUST drop, with no `ack`, one whose
     relation type is not 2, whose card is longer than 8 KiB, or that names a relation it holds from another own
     device. It keeps at most 64 relations of one own device and 256 in all, ended ones included; over that, a new
     one takes the place of the oldest ended one of the same device, or is not kept and gets no `ack`.
   - A received relation that its sharer has not said again for 7 days is no longer acted on (rule 7 lists what
     that is), and an active one not said for 14 days is deleted. Removing the own device that shared it deletes
     it.
   - An own device that received a relation MUST NOT send files for it and MUST NOT show it as a destination.
5. `guardians` (type 19), paired device → person peer: the cards of the paired device's own desktops that have
   feature 16 and have acknowledged the relation by rule 4, 8 at most. A desktop already listed stays listed while
   a newer change of the relation is on its way to it.
   - Only a phone or tablet sends it, and only to a person its user accepted (rule 2) who has not ended the
     relation. `issued` is the higher of the last one + 1 and the current Unix time.
   - It is sent when there is a first desktop to list and when the set of listed devices changes; when only a card
     in it changed, at most once in 24 hours; and again as it is after a `token-rotate` (rule 6). It is not
     acknowledged: a list that could not be sent is tried again at the next look of the queue.
   - The peer MUST accept it only from the paired device of a relation that is not ended; the latest `issued` wins and
     replaces the whole list, an equal one is ignored, an older one too unless the one held is more than 48 h ahead of
     the receiver's clock, and a card that does not verify (§3.3) is left out. An empty list removes them all.
   - The peer MUST treat the listed devices as devices of the relation for holds (§5), card and wake-token queries
     (§8.9) only: it accepts their connections (§6.2 rule 2), seals holds to them, and takes from them, tagged
     (§4.2) with a token of that relation, only `ack` (§5.2 rule 8), `decline` and `wake-tokens`. It never shows
     one as a destination. A device that is itself paired with the peer is not treated as listed.
6. `token-rotate` (type 21): when the user removes an own device that is not a phone or tablet, the device where
   they do it MUST issue, in the same change, a new send token to every person relation it is the paired device
   of that it has shared by rule 4 and whose peer has not ended it: 16 random bytes, numbered the higher of the
   last number + 1 and the current Unix time (the token of the pairing is number 0).
   - It registers the new token (§8.2) before it says it, sends `token-rotate` with the relation id, the token and
     its number, and sends `relation-sync` and `guardians` again.
   - The receiver MUST act on it only when its signer is the paired device of a relation it holds, not ended, and
     key 2 is that relation's id. It ignores a lower number with no answer; a higher one replaces the token it
     sends with. For a higher or an equal number it answers `ack` (type 1: the envelope's transfer id and manifest
     hash), tagged with the token of that number.
   - The sender sends `token-rotate` again until a control envelope from that person arrives tagged with the new
     token: 30 seconds after the first try, then doubling up to one hour, and 30 seconds after the last one when
     anything comes from that person.
   - When it cannot be delivered and the person's phone sleeps, the sender SHOULD wake it (§8.8), as for a send, with
     a `wake-notice` of a random transfer id, 0 files, 0 bytes and key 5 = 2, and then put `token-rotate` in the
     pipe. It wakes at most 4 times until the person has used a new token, however many rotations that takes, at
     least 10 minutes, 1 hour and 24 hours apart. It does not wake a phone or tablet whose `platform` is 4 or 5
     (iOS, iPadOS): the notification extension there takes only the transfer its notice names, so
     `token-rotate` reaches it only while the app is open.
   - The token before: the sender stops registering a replaced token at once, so a person who was away finds it absent at
     the relay until `token-rotate` reaches them, and once the wake tokens they hold are over their sends wait for
     that. For 7 days it still accepts sender tags keyed with it, for what comes by the direct path or was already
     stored. It keeps at most 8 replaced tokens of one person, the newest.
   - Only the device where the user removes the desktop rotates. Removal is one-sided (§3.4): the paired devices
     of other relations do not learn of it and rotate nothing until the user removes it there too.
7. After every start, and after every reconnection to its relay, a desktop MUST wait 60 seconds before it serves
   the relations it received by rule 4 (the `STARTUP_COMPARE` of `hf-identity`), so that its own devices that are
   online can first say that one ended. Until then, and at any time for a relation that is ended, not accepted or
   not said for 7 days (rule 4), it registers no token of such a relation, answers no query for it (§8.9), mints
   no wake token for it, accepts no hold from that person (`decline`, reason 2) and delivers none. A reconnection
   withdraws the token hashes it had registered until the wait is done again. It registers the token of a
   received relation only when the card of the device that shared it names the desktop's own relay (§3.3). The
   wait does not end early: version 1 has no exchange that says "nothing changed".

## 4. Envelope

An envelope is one transfer: a head (object 0) and zero or more chunks (objects 1 to N). The same bytes travel on
every path and through every holder.

### 4.1 Header

`envelope-header` is in clear, inside the head. Relays, holders and the network see it.

| Key | Field | Type | Check | Meaning |
|---|---|---|---|---|
| 1 | suite | uint | yes | 1 = `age::pq` + Ed25519 + BLAKE3 + Padmé, as specified here |
| 2 | transfer_id | id16 | yes | Random per transfer; repeated only by a resend (§4.7) |
| 3 | padded_size | uint | yes | Body length after padding; 0 for kinds 2 and 3 |
| 4 | prekey_created | time | yes | `created` of the recipient prekey the envelope was sealed to |
| 5 | chunk_count | uint | yes | N; 0 for kinds 2 and 3 |
| 6 | sender_tag | hash32 | yes | §4.2 |

Key 7 is reserved and MUST NOT be used: nothing in clear says which transfer a control envelope refers to. A decoder
MUST reject a header that carries key 7, unlike an unknown key, which it ignores (§2.2).

A decoder MUST reject with `bad-request` a header whose `chunk_count` is not `ceil(padded_size / 16 MiB)` (§4.4), or
whose `chunk_count` is above 16384 (§4.3).

`head = {1: envelope-header, 2: manifest age object}`. Key 2 MUST NOT be empty (`bad-request`); its length against
the manifest limit (§4.3) is checked by whoever parses the age header.

### 4.2 Sender tag

The header does not name the sender. A receiver that cannot open the manifest (for example because the prekey was
deleted) needs to know whom to ask for a resend. The tag lets it find the relation without telling anyone else:

```
k   = derive_key("homeflight 2026-12-13 sender tag", send_token)
tag = keyed_hash(k, transfer_id)
```

`send_token` is the token the receiver issued to the sender's relation (§8.2). A device sealing an envelope to
itself (a watch notice, §8.7) uses its self token, 16 random bytes it creates once and never gives to anyone. The
receiver computes the tag for each token it has issued, for its self token, and with the key of its own add (the
first `introduce` from an own device, §3.4), and finds the match. Outsiders see a value that changes with every
transfer. After opening the manifest, the receiver MUST check that the tag matches the token of the relation of the
signer, or for an `introduce` from a member of its list, the key of its own add, and MUST reject the envelope
otherwise. A signer that counts for a relation without being its paired device (a guardian listed in `guardians`,
§3.5 rule 5) tags with the token the receiver issued to that relation, which every own device of the peer holds
through `relation-sync`.

### 4.3 Manifest

The manifest is `signed-manifest = signed<manifest>`, domain `homeflight/v1/manifest`, signed by the sender's
identity key. Its encoded bytes are followed by zero bytes up to `padme(len)` (§4.5) and the result is encrypted as
one age object with exactly one recipient: the prekey named by header key 4. That age object is head key 2.
"Exactly one recipient" means one `mlkem768x25519` stanza. The `age` crate 0.13 always adds a random grease stanza
as well, so the header carries two stanzas; a receiver MUST accept that and MUST NOT count on a fixed header length.
Only someone holding the file key can add a stanza (the header is MACed with it), so the receiver does not check
the number.

| Key | Field | Type | Check | Meaning |
|---|---|---|---|---|
| 1 | transfer_id | id16 | yes | MUST equal header key 2 |
| 2 | kind | uint | yes | 1 files, 2 control (§7), 3 note (§4.8) |
| 3 | sender | ed25519-pk | yes | Identity of the signer |
| 4 | recipient | device-id | yes | MUST equal the receiver's own device id |
| 5 | created | time | yes | When the manifest was signed |
| 6 | expires | time | yes | Last moment any holder may keep the envelope |
| 7 | resend | uint | yes | 0 for the original; n for the n-th resend (§4.7) |
| 8 | prekey_created | time | yes | MUST equal header key 4 |
| 9 | folder_id | id16 | | Kind 1: the folder asked for; the receiver decides |
| 10 | files | [1..4096 file-entry] | yes | Kind 1 only |
| 11 | chunk_size | uint | yes | Kind 1 only; MUST be 16777216 (16 MiB) |
| 12 | chunks | [hash32] | yes | Kind 1 only: BLAKE3 of each encrypted chunk object, in order; length MUST equal header key 5 |
| 13 | padded_size | uint | yes | Kind 1 only; MUST equal header key 3 |
| 14 | control | map | yes | Kind 2 only (§7) |
| 15 | note | map | yes | Kind 3 only (§4.8) |

File entry: `{1: name, 2: size, 3: media type, 4: modification time, 5: BLAKE3 of the plaintext file}`. Names are
a single path component; the receiver MUST sanitise them again in its one sanitiser and
MUST NOT trust the sender's sanitising.

Manifest plaintext limits: at most 3 MiB before encryption; names at most 255 bytes; at most 4096 files; at most
16384 chunks (256 GiB). A receiver MUST check the age object length against the limit before decrypting.

Decoding the plaintext: the receiver decodes exactly one CBOR item, then MUST check that the remaining bytes are all
zero and that the total length equals `padme(item length)`, and MUST reject the manifest otherwise.

### 4.4 Body and chunks

1. The body plaintext is the concatenation of the files' contents in manifest order, followed by `padme(L) - L` zero
   bytes, where `L` is the sum of the file sizes. Its length is `padded_size`.
2. The body is cut into `N = ceil(padded_size / 16 MiB)` pieces of 16 MiB; the last one may be shorter. `N` is 0
   when `padded_size` is 0.
3. Each piece is encrypted as its own age object, with its own file key, with exactly one recipient: the same prekey
   as the manifest (one recipient stanza plus `age`'s grease stanza, §4.3). Object `i` (1-based) is the encryption
   of piece `i`.
4. `chunks[i-1] = BLAKE3(object i bytes)`.
5. An encrypted chunk object MUST NOT exceed 16 MiB + 16 KiB.

### 4.5 Padmé

For a length `L`:

```
padme(L) = L                                  if L < 2
E = floor(log2(L))
S = floor(log2(E)) + 1
z = E - S
m = (1 << z) - 1
padme(L) = (L + m) & ~m
```

The result is never more than 12 % above `L` for the sizes Homeflight sends.

### 4.6 Receiving an envelope

A receiver MUST perform these checks in this order and MUST stop at the first failure:

1. Decode the head within the limits of §13. Check `suite = 1`.
2. Find the prekey whose `created` equals header key 4. If none, or it was deleted: drop the head if its
   `transfer_id` was accepted in the last 30 days (by id alone: the sender is not known at this step; step 7 uses
   `(sender, transfer_id)`), or if header key 4 is not the `created` of a prekey this device
   ever had (a device remembers the `created` of its prekeys for 30 days after deleting them); otherwise go to §4.7.
3. Decrypt the manifest age object with that prekey. Check the padding (§4.3).
4. Verify the manifest signature. The sender MUST be the identity of a known relation (or an own device), not
   blocked and not ended. The identities a contact listed in `guardians` count only for holds and queries, as
   §3.5 rule 5 says.
5. Check the sender tag (§4.2), and that keys 1, 4, 8, 13 and the chunk count match the header and the receiver.
   For kind 1 also check, with checked arithmetic: `padded_size = padme(L)` where `L` is the sum of the file sizes,
   and `chunk_count = ceil(padded_size / 16 MiB)`. Key 13, when present, MUST equal header key 3 whatever the kind.
   Each kind carries only its own fields: kind 1 requires keys 10 to 13 and MUST NOT carry keys 14 or 15; kind 2 requires
   key 14, MUST NOT carry keys 9 to 13 or 15, and its header has `padded_size` 0; kind 3 requires key 15, MUST NOT
   carry keys 9 to 14, and its header has `padded_size` 0 and `chunk_count` 0. For an unknown kind only these header
   checks apply and nothing about its body is checked; the receiver answers it as §7.3 says.
6. Freshness: `created ≤ now + 48 h`; `now ≤ expires + 48 h`; `expires ≤ prekey_created + 14 days`;
   `expires - created ≤ 7 days` (the longest wait).
7. Replay: reject a `(sender, transfer_id)` accepted in the last 30 days, unless §4.7 allows it. A control (kind 2)
   needs no such record, as each type has its own order: `card-update` its `seq`; `token-rotate` its number;
   `guardians`, `folders` and `push-registration` their `issued`; `relation-sync` its counter. Of `wake-tokens` the
   latest to expire are kept, and none minted before the card or registration by which the phone took its push
   token back or changed it. An `ack`, a `decline` and a `revoked` do nothing the second time.
   The head of a transfer the receiver has whole MUST be answered with its `ack` again: a sender that sent every
   object and has no `ack` sends the head alone again after 5 s, and then after twice as long each time while it
   waits.
8. Kind and permission: the card of this device includes the kind; for kind 1 the sender is an own device, or a
   person relation that grants the folder (or the inbox), and for kind 3 the sender is an own device or a relation.
   A person's device MUST NOT send kind 1 except to the inbox or the granted folder, and MAY send kind 3 (§3.5
   rule 2). The first kind-1 or kind-3 envelope from a person MUST wait for the user's answer; a refusal is a
   `decline` (reason 1) and ends nothing else. A receiver MUST fetch and check object 0 before any chunk, and MUST NOT fetch
   chunks (for example `GET` them from the pipe, which counts against its quota, §10) of a transfer it has not
   accepted.
9. For each chunk `i`: check `BLAKE3(object i) = chunks[i-1]` before decrypting it, then decrypt it with age and check
   that the plaintext is exactly 16 MiB long, or for the last chunk exactly `padded_size - (N - 1) × 16 MiB`. A chunk
   that fails any check MUST NOT be written to the destination; the receiver asks for it again with `chunk-retry`
   (at most 3 attempts per chunk) and after that aborts. Key 4, `attempt`, is 1 or 2 when a chunk
   broke or was rejected, and also 1 when nothing has. The value 3 is never a third attempt: a receiver sends it
   only in the `chunk-retry` it sends when the head of a transfer it had stored arrives again, or when the head of one
   it is receiving comes again by the direct path (§6.2) and nothing of it was taken for 2 s. A sender that has
   put the chunk named there since the last head it put ignores that `chunk-retry` once, without counting it, as
   it was asked before that chunk could arrive; otherwise it treats it as any other. A receiver MAY decrypt a chunk a 64 KiB
   segment at a time (age authenticates each segment) into temporary storage, so that it never holds a whole chunk;
   it then commits those bytes only after every check of the chunk has passed (hash, exact length, padding all
   zero) and discards them otherwise. Bytes of a failed chunk may reach temporary storage, never a committed output.
10. Write the files to a `.partial` file and rename it atomically only after every chunk is verified, the padding is
    all zero and each file's BLAKE3 matches its entry.
11. Send a signed `ack` (§7) to the sender.

A receiver MUST NOT reveal through its answers which of the checks 1 to 6 failed; on any of them it drops the
envelope and answers, at most, with a generic `error-msg` (code `rejected`) if the path is live.

A sender MUST count an `ack` only when it is signed by the identity the manifest was addressed to (the device whose
id is manifest key 4) and its key 3 is the hash of the manifest that sender sent last for that transfer. One that a
guardian passes on counts by the same rule, applied to what the target signed (§5.2 rule 10).

### 4.7 Resend after a deleted prekey

1. A receiver that holds a head whose prekey it has deleted identifies the relation by the sender tag (§4.2). If no
   tag matches, it drops the head.
2. It sends `resend-request` (§7) with its newest signed prekey and resend number `n` (1 for the first request for
   that transfer), by the path the head came from when that path is live, and otherwise by the normal routes.
3. The sender re-wraps the age header of every chunk for the new prekey, keeping each chunk's file key, or re-seals
   from the original files if it cannot; re-sealing needs the original files unchanged, and the sender MUST check
   their BLAKE3 against the manifest it sent last and give up the resend (rule 6) if one differs. It writes a new
   manifest with the same `transfer_id`, `resend = n`, the new `prekey_created`, the new chunk hashes and a new
   `expires` within the age rule, signs it, and sends the new head and chunks. The sender MUST keep the per-chunk file keys encrypted with its key vault until the ack or `expires`.
4. A receiver MUST accept a repeated `transfer_id` only if the manifest's `resend` equals a resend number it sent
   for that transfer and has not yet been used.
5. A sender MUST ignore a `resend-request` unless the transfer is still pending (not delivered, expired or
   cancelled), the request is signed by the identity the transfer was addressed to, and the new prekey's `created`
   is later than the `prekey_created` of the manifest it sent last. It answers at most 3 requests per transfer and
   16 per relation in 24 hours.
6. If the sender cannot resend a pending transfer, it moves it to "Couldn't deliver".

### 4.8 Notes (kind = 3)

A note is a short text or a link, carried inside the signed manifest at key 15: no body, no chunks, `padded_size = 0`,
`chunk_count = 0`, like a control message (§7.1). A device whose card lists feature `3` accepts kind 3. A note goes
to the receiver's "Received" history, never to a folder, and it is subject to §4.6 checks 1 to 8.

`note = {1: type, 2: text, 3: url, 4: title}`:

| Key | Field | Type | Meaning |
|---|---|---|---|
| 1 | type | uint | 1 text, 2 link. Any other value: the receiver MUST drop the note and answer `unsupported` naming the type (§7.3) |
| 2 | text | tstr, 1 to 65536 bytes | Type 1 only, required; UTF-8 |
| 3 | url | tstr, 1 to 4096 bytes | Type 2 only, required; UTF-8, not interpreted by the wire layer |
| 4 | title | tstr, 1 to 256 bytes | Optional, both types |

A type 1 note MUST NOT carry key 3 and a type 2 note MUST NOT carry key 2 (`bad-request`). The decoder checks UTF-8
and the lengths of §13 and nothing else: it does not parse a URL or strip characters. What to show, open or copy is
decided by the receiver alone; the manifest carries no action, so a sender cannot order one. Cleaning text and URLs is
done in one place on the receiver, not by the wire layer.

Fallback: a sender MUST NOT send kind 3 to a card without feature `3`. `plan()` then sends the note as a kind-1 file,
`texto.txt` (type 1) or `enlace.txt` (type 2, the URL as text), never as `.url` or `.webloc`, and tells the user that
it arrives as a text file.

## 5. Holders

A holder keeps an envelope for a device that is not reachable now: a guardian PC or the server
mailbox (§8.10). A holder never has the keys to open the envelope.

### 5.1 Hold head

When a sender hands a transfer to a guardian, object 0 is `hold-head = {1: sealed instructions, 2: head}` instead of
the plain head. The chunks are unchanged. Key 1 is an age object with one recipient, the guardian's current prekey,
whose plaintext is `signed-hold = signed<hold-instructions>`, domain `homeflight/v1/hold`, signed by the sender's
identity. No padding is applied to the instructions.

| Key | Field | Type | Check | Meaning |
|---|---|---|---|---|
| 1 | transfer_id | id16 | yes | MUST equal the head's transfer id |
| 2 | sender | ed25519-pk | yes | Signer |
| 3 | target | signed-card | yes | Card of the device to deliver to |
| 4 | send_token | send-token | yes | Token for the target's relays (delegated) |
| 5 | wake_token | wake-token | | To wake the target. Version 1 sends none, and a guardian ignores it: it wakes the target with a token of its own (§5.2 rule 9) |
| 6 | hold_until | time | yes | MUST NOT be later than the manifest's `expires`, which the holder cannot see; the sender guarantees it |
| 7 | objects | uint | yes | 1 + number of chunks |
| 8 | total_bytes | uint | yes | Sum of all object lengths |
| 9 | holder | device-id | yes | Device id of the guardian the instructions are for; it MUST equal the holder's own id, so instructions cannot be re-sealed to another guardian |

### 5.2 Holder rules

1. A guardian MUST accept a hold only when (a) its signer is a device paired with it as an own device and the
   target is another device paired with it as an own device, or (b) from the identity of a person relation of its
   owner (known through `relation-sync`, §7.2 type 15, and not ended, §3.5 rule 3), when the target is one of its
   owner's devices. Senders learn the guardians of a contact from the `guardians` control (§3.5 rule 5).
2. It MUST refuse a hold that exceeds its free space, its `guardian` limits (by default 7 days and 10 GB), or whose
   `hold_until` is in the past, or whose key 9 is not its own device id.
3. It delivers each object exactly as received, unwrapping object 0 to the plain head, using the target card's
   paths (§6): iroh first, then the relay pipe.
4. It deletes the transfer when it receives an `ack` or `cancel` for it (below); or `hold_until` passes; or the
   sender's relation is revoked; or the signer or the target of an own hold is no own device of it any more. It MUST
   look at the last two again before each delivery, so that a removed device, perhaps a stolen one, gets nothing; when
   only the target went, it tells the signer with a `decline`. After delivering every object it keeps them 24 hours at most, to answer
   `chunk-retry`.
5. Acks, cancels and chunk retries for a holder are kind-2 envelopes addressed to the holder itself (sealed to its
   prekey, signed by their sender). The holder acts on one only when its signer is the signer of the hold or the
   identity of the target card in the instructions, and its key 2 names a transfer it holds. A sender that handed a
   transfer to a holder, or any object of it, MUST send that holder its own `ack`, `cancel` or `chunk-retry` for the
   transfer when it receives the target's `ack` or `chunk-retry` or cancels. An `ack` that does not reach a holder
   goes again when the sender hears from that holder, for 7 days, after a restart too. A `cancel` that does not reach
   the target, a holder or the mailbox goes again until it does or the envelope expires, after a restart too; that of
   a send whose target its user removed, for 7 days.
6. A guardian keeps copies of the newest signed cards of its owner's devices and answers card queries for them
   (§8.9), so that senders can get a fresh prekey.
7. (reserved: serving a pull, §6.2 rule 6. Path 2 is reserved too.)
8. A guardian that has every object on disk MUST tell the signer so with an `ack` whose key 3 is the plain BLAKE3 of
   the head it keeps (key 2 of the hold head, as it delivers it), and again whenever an object of that hold comes
   again.
   That `ack` is never "Delivered" nor an order to delete. Until it comes the sender MUST NOT say that the guardian
   holds the transfer, silence included; a `decline` that comes after it takes it back.
   A hand-over that was cut MAY go on after object 0 with the last object the guardian took. If that `ack` does not
   follow the last object, the sender gives every object again from the first.
9. A guardian MAY wake (§8.8) the target of a hold that has every object, when the target is a phone of its own
   owner that sleeps, with the target's wake token it has or mints from its `push-registration` (§11.2), never with
   key 5 of the instructions, and never for a transfer that needs two taps. For a person's hold the relation MUST
   be live and accepted. The `wake-notice` is signed by the guardian, tagged with the token the target gave the
   guardian, and has key 7. The limits of §8.8 are counted for each hold.
10. A guardian that gets the target's `ack` for a hold keeps its `signed-manifest`, byte for byte, until one hour after
   `hold_until`, and gives it to the hold's signer when that one is there, after a restart too: an `ack` whose keys 2
   and 3 are those of the target's and whose key 5 is that `signed-manifest`, the **receipt**. That it went is not that
   it was taken: the guardian drops it only when the signer sends its own `ack` for the transfer (rule 5), when that
   hour passes, or when the relation with the signer or the pair with the target ends, and until then gives it again
   when the signer is there, each time after a longer wait (this version: 1 minute, twice as long each time, 6 hours at
   most; from 1 minute again after a restart). What it keeps MUST be bounded, for each signer and in all; a sender that
   gets no receipt sees its send expire. The receipt is no new signature: it has the domain `homeflight/v1/manifest` and
   names the target (key 3), the guardian it was said to (key 4) and, in its control, the transfer and the manifest hash.
   The sender counts it as the target's `ack` only when it has at most 1024 bytes, is a `signed-manifest` of kind 2
   whose signature verifies, its key 3 is the identity the send was addressed to, its key 4 is the device id of the
   guardian that signed the outer `ack`, which is still a guardian for that identity, its control is an `ack`, and
   keys 2 and 3 of that one are the transfer and the hash of the manifest sent last for it (§4.6). Its times are not
   checked. A send that expired or was cancelled becomes delivered while the sender still has its record with that hash,
   also by the target's own `ack`; one that ended otherwise stays as it is. Each time it counts, also for a send that ended, the sender MUST send the guardian its own
   `ack`; it sends none for a send it has no record of, so that guardian goes on until the hour passes. A byte string
   that is no such receipt is ignored, and the rest of the `ack` is read as if key 5 were not there: a guardian's own
   word is never "Delivered" (rule 8). A key 5 that is no byte string, or is longer than a manifest may be (§13), is
   `bad-request` for the whole `ack`. A sender that does not know key 5 ignores it (§2.2), and no head has the hash in
   key 3.

## 6. Transports

### 6.1 Objects

Every path moves objects identified by `(transfer_id, n)`: `n = 0` is the head (or hold head) and `n = 1..N` are the
chunks. `n` is at most 16384 (§4.3); a larger `n` in an `object-header` is `bad-request`. Control envelopes are
transfers with only object 0. The order of arrival does not matter; a receiver MUST
NOT decrypt chunks before it has verified the manifest.

Limits: object 0 at most 4 MiB; chunk objects at most 16 MiB + 16 KiB; a receiver MUST reject a declared length
above these before reading the bytes.

### 6.2 iroh (path 1 and its relay, path 3)

1. ALPN: `homeflight/1`.
2. A device MUST close, during the handshake, any connection from a node id that is not in a card it holds (§3.3
   rule 4), with QUIC application error code 1.
3. Pushing an object: the sender opens a unidirectional stream and writes one `object-header`
   (`{1: transfer_id, 2: n, 3: length}`) followed by exactly `length` bytes, then finishes the stream. A receiver
   MUST reject a stream whose length exceeds §6.1 or whose bytes do not match `length`.
4. At most 4 object streams in flight per connection in each direction.
5. Control envelopes travel the same way, in both directions, on the same connection.
6. (reserved: a device asking a guardian for what it holds for it, with `pull-request`, `{1: its device id}`, and
   `pull-done`, `{1: number of objects}`.) Version 0.1.0 has the two messages and does not use them: a guardian
   delivers by itself (§5.2), and a device accepts no bidirectional stream.
7. The CBOR header on a stream MUST be a single item of at most 256 bytes.
8. Greeting: as soon as a connection is open, whoever opened it, each side pushes one object with a
   `transfer_id` of 16 zero bytes, which no transfer has, and `n` 0. It carries its current signed prekey, so that two
   devices that have not met for 14 days, and so can seal nothing to each other, need no relay. The body is one
   box or more, each after its length in 2 bytes, big-endian: the reply body of a card query (§8.9 rule 3) with
   `aad` the sender's own device id, one box for each send token it issued to that peer and still serves; at most
   40 KiB in all.
   - It is sent only to a node id that is in the newest card the sender holds of a paired device whose relation has not
     ended. Any other peer gets no greeting and no notice of it.
   - At most one per connection and direction, and to one peer at most one a second, however often it connects: a
     later one waits. A receiver drops a second one unread.
   - Nothing waits for it, and it answers nothing, unless the prekey held of the peer would not cover the envelope to
     seal. Then the receiver takes the first good answer of the greeting and the card query, asked at the same time,
     and applies to both the checks of §8.9 rule 3.
   - A receiver that does not know it finds an object 0 that is no head: it drops it (§4.6) and MUST keep the
     connection. It is never sent by the relay pipe.
   - It travels on a stream of rule 3 and counts among those of rule 4. It is kept in memory only.
9. Local network: a device announces itself by mDNS and finds its paired devices the same way, so that the direct
   path needs no relay (§6.5).

### 6.3 (reserved)

Version 1 has no direct HTTP server on the PC (path 2).

### 6.4 Relay pipe (path 4)

Specified in §8.6. The relay forwards the bytes of one object at a time.

### 6.5 Finding peers on the local network

Devices find each other on a local network with mDNS and DNS-SD (RFC 6762, RFC 6763), in the form the iroh
library uses. What is found is only an address to try: the handshake of §6.2 rule 2 proves who answers there, and
nothing is sent to an address before it. What the local network learns from this is in threat-model.md R21.

1. Records. The service is `_irohv1._udp.local.`. The instance is the device's iroh node id: its 32 bytes in
   base32 without padding, lower case, 52 characters. A device announces one PTR record from the service to its
   instance; for each UDP port its endpoint listens on, one SRV record (priority 0, weight 0) whose target is
   `{instance}-{port}.local.`, with an A or AAAA record for each IP address on that port; and a TXT record
   `v=1`. Every record has a TTL of 120 seconds. It announces its IP addresses and nothing else: never its relay,
   its name or its card.
2. Listening. A device listens on `224.0.0.251:5353` and `[ff02::fb]:5353` on every interface that is up, can
   multicast and is not the loopback, and joins again when the interfaces change. It reads PTR, SRV, A and AAAA
   records in any section of a response, in any order and split over packets. It MUST ignore a response whose
   source port is not 5353, and one over IPv6 whose source address is not link-local.
3. What is kept. A device keeps an instance only when its name is the node id in a card it holds of a paired
   device whose relation has not ended; any other name is dropped unread. It ignores its own instance, a SRV
   with port 0, and addresses that are unspecified, multicast or IPv6 link-local. A TTL counts for 75 minutes at
   most, and a TTL of 0 removes the record. A cache-flush record replaces only what the same source address said
   more than one second before. Every table is bounded: 256 instances, 4 SRV records an instance, 256 hosts,
   16 addresses a host and 16 a peer.
4. Asking. A device asks `PTR _irohv1._udp.local.` when it starts listening. What an answer left out it asks for
   by its own clock, never in answer to a packet: at most 8 questions a second, each missing record at most three
   times, and again only a minute after the last try.
5. One-shot questions (RFC 6762 §6.7), for a host whose firewall lets in only what answers a port that asked.
   From a port of its own on each IPv4 interface, a device asks `PTR _irohv1._udp.local.` every 2 seconds (once a
   day on Android), and takes answers only from an address of that interface's network. A device MUST answer such
   a question, when it comes from an address of one of its own networks and from a port other than 5353, at once
   and by unicast to the asking address and port: its PTR, TXT, SRV and A records in one packet, with a TTL of
   10 seconds, naming only its address on that network. It answers one asker at most once a second, and at most
   32 askers in one second.
6. iOS. There the app, not the engine, registers the service of rule 1 with the system's Bonjour (the instance,
   the IPv4 port, `v=1`) and browses for it; the engine opens no multicast socket. What the app tells the engine
   is held to rule 3 and is forgotten two minutes after it was last told.
7. Dialing. While its relay is not connected, a desktop dials the paired devices it hears: 2 seconds after it
   first hears one, then doubling up to one minute while that one does not answer, one dial at a time to each,
   each of 10 seconds at most. A phone or tablet dials nobody on its own; it uses what it found when it has
   something to send.

## 7. Control messages (kind = 2)

### 7.1 Carrier

A control message is an envelope of kind 2: a fresh `transfer_id`, `padded_size = 0`, `chunk_count = 0`, and the
control map at manifest key 14. The transfer a control message refers to is only inside it (key 2 of types 1 to 6,
13 and 16), never in clear. The manifest signature is the signature of the control message: every control message
is signed by the sender's identity and encrypted to the recipient's prekey. It travels by any path, including
holders.

Control envelopes are subject to §4.6 checks 1 to 8. The replay check uses their own `transfer_id`.

### 7.2 Types

| Type | Name | Fields | From → to | Meaning |
|---|---|---|---|---|
| 1 | ack | 2 transfer, 3 manifest hash, 4 received at, 5 receipt (optional) | Receiver → sender; sender or receiver → holder; holder → sender | Every chunk verified and written. The only basis for "Delivered"; to a holder, the order to delete (§5.2); from a holder, that it keeps the transfer (§5.2 rule 8) or, with key 5, that the target has it (§5.2 rule 10) |
| 2 | decline | 2 transfer, 3 reason | Receiver → sender | Reasons: 1 by user, 2 blocked, 3 no space, 4 quota, 5 too big; any other value is kept and shown as "other reason" |
| 3 | resend-request | 2 transfer, 3 new signed prekey, 4 resend number | Receiver → sender | §4.7 |
| 4 | chunk-retry | 2 transfer, 3 chunk indexes (1..64), 4 attempt (1..3) | Receiver → sender; sender or receiver → holder | §4.6 step 9, §5.2 rule 5 |
| 5 | cancel | 2 transfer, 3 reason | Sender → receiver and holders | Reasons: 1 by user, 2 expired, 3 corrupt, 4 revoked; any other value is kept and shown as "other reason" |
| 6 | unsupported | 2 transfer, 3 kind or type | Either | Answer to an unknown payload kind or control type |
| 7 | card-update | 2 signed card | Device → relations and own devices; forwarder → introducer | New prekey, node id or relays. Between own devices it may carry the card of another member (§3.4, introduction) |
| 8 | wake-tokens | 2 [1..8 wake-token] | Receiver → sender | Refill on use |
| 9 | (reserved) | | | Not used |
| 10 | revoked | 2 relation id, 3 time | Revoker → revoked | Signed notice of revocation |
| 11 | (reserved) | | | Not used |
| 12 | (reserved) | | | Not used |
| 13 | wake-notice | 2 transfer, 3 file count, 4 total bytes, 5 how to fetch, 6 media type, 7 sender | Sender or guardian → asleep receiver | The encrypted content of a push (§11.4) |
| 14 | push-registration | 2 service, 3 push token, 4 topic or project, 5 environment, 6 mailbox, 7 relay, 8 issued, 9 valid until | Phone → own PCs | Lets own PCs mint wake tokens for the phone; a PC keeps the one with the newest `issued`. Key 9 is at most 7 days after key 8; the phone sends a new one whenever it is active, and a PC MUST NOT mint with an expired one (§11.2 rule 6) |
| 15 | relation-sync | 2 relation, 3 type, 4 peer card, 5 token to peer, 6 token from peer, 7 grant, 8 active, 9 counter, 10 accepted | Own device → own desktops | Shares a relation so own desktops can hold, mint and register its token. `active = false` is final, otherwise the highest counter wins; absent key 10 means not accepted (§3.5 rule 4) |
| 16 | error | 2 transfer, 3 code | Either | §12; an unknown code is kept and shown as "other reason" |
| 17 | (reserved) | | | Not used |
| 18 | (reserved) | | | Not used |
| 19 | guardians | 2 [0..8 signed-card], 3 issued | Paired device → person peer | Current cards of the sender's owner's guardian PCs; the latest `issued` wins (§3.5 rule 5) |
| 20 | (reserved) | | | Not used |
| 21 | token-rotate | 2 relation id, 3 send token, 4 token number | Paired device → person peer | Replaces the token the receiver uses toward the sender, if its number is higher than the one held (§3.5 rule 6) |
| 22 | (reserved) | | | Not used |
| 23 | receive-prefs | 2 open links, 3 copy texts and images, 4 open files, 5 issued | Own device → own devices | Reserved format, not used in version 1 (§7.4) |
| 24 | folders | 2 [0..64 folder], 3 issued | Own device → own devices | The folders of a PC as destinations for its owner's other devices; the highest `issued` per sending device wins (§7.5) |

Types 15, 19 and 21 keep their format; the rules for using them are §3.5 rules 4, 5 and 6.

`ack` key 3 is the BLAKE3 hash of the signed manifest acknowledged (§2.3 rule 5), so that an ack for an old resend
does not count for a newer one. An `ack` also acknowledges a control message that asks for one (`card-update`
between own devices, `relation-sync`, `token-rotate`, `folders`): key 2 is then the `transfer_id` of the control
envelope that carried it and key 3 the hash of that envelope's manifest. From a guardian, key 3 is the hash of the
head it keeps (§5.2 rule 8), except with key 5 (§5.2 rule 10). One `ack` may arrive twice, by the direct path and by the pipe; the second does nothing.

`wake-notice` key 5: 1 open the app, 2 fetch now from the pipe, 3 reserved (path 2), 4 two
taps. Key 6 is at most 64 bytes, less than a file's media type (127): a sender omits it when
the first file's media type is longer, and when the files are not all images. Key 7 is the identity that signed the
hold, and only a guardian's notice of a transfer it holds has it. Such a notice has 0 in key 3 when the hold is
object 0 alone and 1 otherwise, which is no count, and the bytes held in key 4: the guardian cannot see more. A
receiver uses key 7 only as §11.4 says.

Only own devices (devices paired with it as own) may send types 9, 11, 12, 14, 15, 18, 23 and 24; a receiver MUST
drop them from anyone else. Type 19 is accepted only from the paired device of a person relation, and type 21 only
from the peer of that relation (§3.5 rules 5 and 6).

### 7.3 Unknown kinds and types

A receiver that gets a manifest with an unknown `kind`, or a control map with an unknown type, MUST answer with
`unsupported` naming it, unless the message was itself `unsupported` or `error`, and MUST NOT act on
it otherwise.

### 7.4 Receive preferences (type 23)

Not used in version 1: no device sends `receive-prefs`, and a device that receives one refuses the envelope
(§4.6) and keeps nothing. What follows is the format kept for a later version.

`receive-prefs = {1: 23, 2: open links, 3: copy texts and images, 4: open files, 5: issued}`: three booleans and the
time the user last changed them. They travel only between own devices, as a control message to each of them; they
are never in a card, so a contact never learns them. A receiver MUST drop the message from anyone who is not an
own device (§7.2), and keeps the one with the highest `issued`, ignoring an older or equal one. An
own device that has none holds all three as `false`. A preference only says what the receiving device may do by
itself; a sender cannot read or change it.

### 7.5 Folders (type 24)

`folders = {1: 24, 2: [0..64 folder], 3: issued}`, `folder = {1: folder_id, 2: label}`: the folders a PC offers
as destinations and their labels, up to 64 folders, each label 1 to 64 bytes of UTF-8, with no duplicate
`folder_id`. They travel only from an own device to its own devices, as a control message to each of them; a
receiver MUST drop the message from anyone who is not an own device (§7.2), and keeps the list
with the highest `issued` per sending device, ignoring an equal one, and an older one unless the one held is more
than 48 h ahead of its clock. The list is never in a card, so a person never learns it.

`issued` is the higher of the last one + 1 and the time of the change. A device sends its list to each of its own
devices once it has one, and again after every change. The receiver answers a list it keeps, and one it already
holds or has passed, with an `ack` (type 1: the envelope's transfer id and manifest hash). Until that `ack` comes
the sender sends the list again, in a new envelope, at the looks of its queue and at least 30 seconds apart, three
more times at most in one run of the app; the next start begins again. A `card-update` (type 7) between own
devices is acknowledged and repeated the same way.

## 8. Relay API (`hf-relay`)

All endpoints are under the relay origin, over TLS 1.3. Bodies are CBOR with
`Content-Type: application/cbor`, except the bytes of objects (`application/octet-stream`). Every error response
carries a `relay-error` body (§12) unless this section says the relay answers `404` with an empty body.

### 8.1 Mailboxes

1. For each relay it uses, a device creates a random Ed25519 mailbox key. Keys MUST NOT be shared between relays or
   with the identity.
2. `mailbox-id = derive_key("homeflight 2026-12-13 mailbox id", mailbox_pk)[0..16]`. In paths it is 32 hex digits.
3. The relay keeps everything about mailboxes in RAM: the registration, the live connection, the
   registered token hashes, watches and quota counters. A relay restart forgets all of it. Without a connection it
   keeps the registration (id, public key, time of the last connection) for 30 days, and no token hashes.

### 8.2 Send tokens

1. A send token is 16 random bytes issued by the receiving side of a relation. In a person relation each side issues
   one to the other; between own devices, each device issues one to each other own device. One token is valid for
   all the devices of the issuer's owner that share the relation (§7.2 type 15).
2. The relay never sees the token itself. It sees `relay-token = derive_key("homeflight 2026-12-13 relay token",
   token)` and registers `token-hash = derive_key("homeflight 2026-12-13 send token hash", relay-token)`. The sender
   tag (§4.2) is keyed from the token, which the relay cannot derive from what it sees.
3. The receiver registers the hashes of the tokens it accepts while it is connected (§8.4). On revocation it stops
   registering the hash at once.
4. A sender presents `HF-Token: base64url(relay-token)`. Until the token is verified, every endpoint that takes one
   MUST answer the same, status and body, whether the mailbox exists, whether it is connected and whether the token
   is valid, so that neither a token nor a mailbox id tells anyone whether a device is online. The pipe (§8.6
   rule 1), presence (§8.11), queries (§8.9) and the server mailbox (§8.10) answer `404` with an empty body to all
   of these; a watch (§8.7 rule 4) is accepted in all of them; a wake (§8.8) is not checked against the mailbox.

### 8.3 Owner requests

Requests a mailbox owner makes over HTTP carry:

- `HF-Key`: base64url of the mailbox key;
- `HF-Time`: decimal `time`;
- `HF-Sig`: base64url of an Ed25519 signature, domain `homeflight/v1/relay-request`, over
  `owner-request-tbs = [method, path, origin, time, BLAKE3(body)]`. `path` is the request target exactly as sent
  (path and query); `origin` is the relay origin (`https://host` or `https://host:port`); `BLAKE3(body)` is over the
  empty string when there is no body.

The relay MUST reject (`401`, `auth-failed`) a request whose time is more than 60 seconds from its clock, whose
signature does not verify, or whose mailbox id in the path does not derive from `HF-Key`. Its `relay-error` then
carries the relay's time (key 3), so that a device with a wrong clock can correct its offset and retry once.

One request may be older: the `GET` of a pipe (§8.6), whose time may be up to 10 minutes behind the relay's clock, and
still at most 60 seconds ahead. A phone hands that download, already signed, to its system, which may start it
minutes later, when the app is not running to sign again. The signature names one object of one transfer, so whoever
repeated it in those minutes would get only a ciphertext.

### 8.4 Live connection: `WS /v1/live`

A WebSocket with subprotocol `homeflight.v1`. Every WebSocket message is binary and holds one CBOR item:
`live-to-client` from the relay, `live-to-relay` from the device. Each is `[type, map]`.

| Type | Direction | Name | Content |
|---|---|---|---|
| 1 | relay → device | challenge | `{1: nonce (32 bytes), 2: relay time, 3: registration challenge}` |
| 2 | device → relay | hello | `{1: mailbox key, 2: signature, 3: iroh node id, 4: registration, 5: reserved, 6: [token hashes], 7: node signature}` |
| 3 | relay → device | welcome | `{1: reserved, 2: quota status}` |
| 4 | device → relay | tokens | `{1: [hashes to add], 2: [hashes to remove]}` |
| 5 | relay → device | pipe-offer | `{1: transfer, 2: n, 3: length, 4: token hash}` (§8.6) |
| 6 | relay → device | query | `{1: query id, 2: kind, 3: token hash, 4: device id}` (§8.9) |
| 7 | device → relay | query-reply | `{1: query id, 2: kind-2 head}` |
| 8 | — | (reserved) | Not used |
| 9 | — | (reserved) | Not used |
| 10 | — | (reserved) | Not used |
| 11 | relay → device | quota-status | `{1: tier (always 1), 2: used today, 3: daily limit, 4: resets at}` |
| 12 | relay → device | error | `relay-error` |
| 13 | — | (reserved) | Not used |

Flow:
1. On upgrade the relay sends `challenge`. The device MUST send `hello` within 60 seconds, its proof of work (§8.5) included, or the relay closes.
   With no room for more connections, a new one takes the place of the oldest whose `hello` the relay has not
   accepted yet, or else of the oldest pairing channel's (§9.3); the relay closes that one without a frame.
2. The hello signature uses domain `homeflight/v1/live-hello` over
   `live-hello-tbs = [nonce, origin, mailbox key, node id]`, by the mailbox key. Key 7 is a signature by the iroh
   node key over the same array, domain `homeflight/v1/node-proof`, which proves the node id.
   The relay keeps the proven node ids in RAM, each with the mailbox of its last `hello`, while the connection lasts
   and for 10 minutes after it. It serves `iroh-relay`'s protocol, version 3, at the URL of §8.13 key 7, only to
   them; one served there stays known while that connection lasts too.
3. If the relay does not have the mailbox registered in RAM, `hello` MUST carry key 4: a proof of work (§8.5).
   Without it the relay sends `error` `pow-required` and closes.
4. The relay answers `welcome`.
5. At most one live connection per mailbox: a new one replaces the old one, which the relay closes.
6. The relay sends a WebSocket ping every 30 seconds and closes a connection silent for 90 seconds.
7. Limits: one CBOR item per message, at most 64 KiB; at most 4096 registered token hashes per mailbox; at most
   1024 hashes per `tokens` message.

### 8.5 Registration and proof of work

1. The registration challenge (key 3 of `challenge`) is opaque to the device. The relay makes it stateless, for
   example as a MAC over a 5-minute time window with a secret only it knows, and MUST reject one older than 5
   minutes.
2. The device searches for a 16-byte `nonce` such that
   `Argon2id(password = mailbox_pk || nonce, salt = challenge, secret = empty,
   associated data = "homeflight/v1/pow", memory m KiB, t iterations, p lanes, 32-byte output)`
   starts with at least `bits` zero bits, counted from the most significant bit of the first output byte (bit 7 of
   byte 0, then bit 6, …, then bit 7 of byte 1), with `m`, `t`, `p` and `bits` from `/v1/capabilities` key 3. The
   defaults are `m = 4096`, `t = 1`, `p = 1`, `bits = 7`, about one second on a phone in total.
3. A device MUST refuse to work on parameters above `m = 65536` (64 MiB), `t = 3`, `p = 1` or `bits = 12`, and then
   treats the relay as unavailable. A relay MAY raise `m` and lower `bits` within these caps.
4. Before running Argon2id, the relay MUST check the challenge's MAC and age and the per-IP limit for registrations;
   only then it recomputes one Argon2id and checks the bits. On success it registers the mailbox.
5. Reconnections, token registrations and wake-token renewals never need a proof of work.
6. A relay MUST choose parameters whose expected solving time on a slow phone stays well below the challenge's 5
   minutes. The device stops searching when the challenge is about to expire and asks for a new one.

A device whose mailbox the relay does not know solves a proof of work. There is no registration voucher.

### 8.6 Pipe: `PUT` and `GET /v1/pipe/{mailbox}/{transfer}/{n}`

One request pair moves one object from a sender to the receiver through the relay, without storing it.

Sender: `PUT /v1/pipe/{mailbox}/{transfer}/{n}` with `HF-Token` and `Content-Length` (REQUIRED).

Receiver: `GET /v1/pipe/{mailbox}/{transfer}/{n}` signed as an owner request (§8.3), with optionally
`HF-Token-Hash` (base64url of the hash of the token it expects, REQUIRED when the receiver has no live connection,
for example in the NSE).

The relay MUST decide on the `PUT` before reading its body:
1. Valid if the token hash is registered by the mailbox's live connection, or equals the `HF-Token-Hash` of a
   waiting `GET` for the same `(mailbox, transfer, n)`, or `hf-push` reported a wake sent (outcome 1) for that
   mailbox and token in the last 50 seconds (§8.8). Otherwise `404`, empty body.
2. Length above §6.1: `413`, `too-large`.
3. Quota (§10): if the receiver's remaining quota today is below `Content-Length`, `429`, `quota-exceeded`, with
   `retry after` until the reset.
4. If the receiver is live, the relay sends it a `pipe-offer`. It waits up to 50 seconds for the matching
   `GET`. If no `GET` comes, `409`, `not-connected`.
5. It then streams the body into the `GET` response, holding at most 1 MiB in RAM per pair, and answers the `PUT`
   with `200` after the last byte was handed to the `GET`. If the `GET` side goes away, `502`, `peer-gone`.
6. Only so many pairs move bytes at once, as the relay's memory allows, and a quarter of them at most for the senders of
   one IP prefix. One more gets `429`, `rate-limited`, on its `PUT` when it meets its `GET`, whose response is cut; it is
   not counted against the quota, and the sender tries again later as after any cut. A `GET` that takes no byte for a
   minute loses its connection, and with it its place.

A `GET` with no matching `PUT` waits up to 50 seconds, then `404`. The `GET` response is `200` with
`Content-Length`. Delivery is not confirmed by the relay: only the receiver's `ack` confirms it.

Counting: the relay counts the bytes of `(transfer, n)` once in 24 hours; repeating a request does not count
again (§10). It counts when the `PUT` meets its `GET` and the bytes start to move, after the check of
rule 3; an empty object is neither counted nor remembered. The memory of counted objects is bounded per source IP
prefix and in total; when it is full the relay forgets the oldest entry rather than refuse, so a repeat of an old
object may be counted twice but nobody can fill the memory and stop the pipe for others.

A `PUT` or `GET` whose client goes away is forgotten at once, whatever it was waiting for.

### 8.7 Watch: `POST /v1/watch/{mailbox}`

With `HF-Token`; body `watch-request = {1: expires, 2: watcher's self wake token, 3: notice}`. Answer `202` with
`watch-created = {1: watch id, 2: expires}`.

1. `expires` MUST be at most 7 days ahead; the relay clamps it.
2. The wake token of a watch is a self wake token (§11.2 rule 4): it names no mailbox and no relation and lasts as
   long as the watch, so that it still works when the watched device comes back days later.
3. The relay keeps the watch in RAM. When the mailbox opens a live connection and registers the watch's token hash,
   it sends the watcher's wake token and notice to `hf-push` (§11.3). It deletes the watch only on outcome 1, or on
   outcome 2, 4 or 6, which no retry changes. On outcome 3 (rate limited) or 5 (provider error) it keeps the watch and
   tries again at most every 10 minutes while the mailbox stays live, and each time it registers that token hash
   again, until outcome 1 or `expires`. The notice is a kind-2 head the watcher sealed to itself (§4.2, self token);
   the relay cannot read it.
4. A watch is accepted whatever its token and whether the mailbox is connected or not (§8.2 rule 4): answering
   differently would tell whether the mailbox exists and whether it is online. A watch on a token hash the mailbox
   never registers never fires and expires on its own; the limits of rule 5 bound it.
5. Limits: at most 16 watches per token hash, 64 per IPv6 /64, 256 per IPv6 /48 and 640 per IPv4 address, which many
   people may share (nothing in a watch proves whose it is); and a global cap, `WATCH_MAX` (default 16384, about 60 MiB). When the cap is reached, a new watch evicts the oldest watch of the
   source (an IPv6 /48, an IPv4 address) that holds the most watches; a watch is never evicted to make room for one
   from that same source, which gets `429` instead. A watch with the same token hash and the same wake token bytes as
   an existing one replaces it instead of adding one. Clients post their pending watches again whenever they start,
   within 30 seconds of each new live connection, at a random moment, and every 6 hours, so that a watch lost to
   eviction or a restart comes back. A restart loses all watches.
6. What the relay learns: the watched mailbox, the watcher's IP (kept only as a keyed hash) and, next to them, the
   watcher's sealed push identity, which `hf-push` opens when the watch fires (threat model R1, §5).

### 8.8 Wake: `POST /v1/wake/{mailbox}`

With `HF-Token`; body `wake-request = {1: wake token, 2: notice}`, the notice being a kind-2 head with a
`wake-notice` at most 2700 bytes.

The mailbox being woken is offline by definition, so the relay cannot check `HF-Token` against it and does not try
(§8.2 rule 4). The authorisation is the wake token: the relay forwards `push-request` with the path mailbox (key 3)
to `hf-push` (§11.3), which checks that the token names that mailbox and is not a self token. Only when `hf-push`
answers outcome 1 does the relay record, for 50 seconds, that this `(mailbox, token hash)` was woken (§8.6 rule 1).
Answers: `202` sent; `410` `expired`; `429` `rate-limited`; `502` `push-failed` (also for undecryptable tokens or a
mailbox that does not match, so that the answer does not tell which). The `(mailbox, token hash)` recorded is the
hash of whatever `HF-Token` the caller sent: only the wake token is checked. Whoever holds a valid wake token can
therefore open the 50-second window for any token value; the device still checks the sender tag of what arrives
(§4.6 step 5), so the window admits bytes, never an envelope the device accepts.

A sender does not wake again within 10 minutes a device that answered no wake, except that each send that needs a tap
rings its own notice, at most 3 of them unanswered at a time. Once anything comes from the device, or the relay says
it is connected, its earlier wakes count for no other send: the next one to the device, asleep again, rings at once.
One send rings at most 3 times, and a guardian that holds it at most 3 times more: each counts only its own wakes.

### 8.9 Queries: `GET /v1/wake-token/{mailbox}` and `GET /v1/card/{mailbox}`

With `HF-Token` and the query parameter `for={device id in hex}`: the device the answer is about (the asked device
itself, or one of its owner's devices when asking a guardian). A device that may not answer about the `for`
device sends no head.

1. The mailbox MUST be live with the token hash registered; otherwise `404`.
2. The relay sends `query` (kind 1 wake token, 2 card) to the live connection and waits up to 10 seconds for
   `query-reply`.
3. A `query` of kind 2 (card): the device answers only if the token hash is the hash of the relay token of a send
   token it issued. The reply body is `nonce || XChaCha20-Poly1305(key, nonce, signed-prekey, aad)`: `nonce` is 24
   random bytes, `key` is `derive_key("homeflight 2026-12-16 prekey reply", that send token)`, `signed-prekey` is
   the device's current signed prekey (§3.2), `aad` is the 16 bytes of the `for` device id. The device never sends
   its card. The relay knows only the relay token (§8.2 rule 2) and cannot read the reply. The asker accepts the
   prekey only if it is signed by the identity it pinned at pairing, its `created` is not older than the prekey it
   already holds and not more than 48 hours in the future, and it can still be sealed to (§4.6 step 6); it asks
   before sealing whenever the prekey it holds would not cover the envelope's `expires`.
   A guardian (§3.5 rule 5) also answers when the token is the one its owner's relation with the asker uses
   (§3.5 rule 4) and `for` is the device that shared it: it boxes, keyed with that token, the newest signed
   prekey it holds of that device. It answers either kind for that device only while the relation is not ended
   and the start-up wait of §3.5 rule 7 is done.
   An own device also answers when the token is the one it issued to another own device and `for` is a third own
   device paired with it: it boxes, keyed with that token, the newest signed prekey it holds of that device. A
   sender so learns that this guardian knows the target; one with no such pairing sends no head and would refuse
   the hold (§5.2 rule 1), so a sender MUST NOT tell its user that it will keep it.
   A `query` of kind 1 (wake token) is answered as before, with a kind-2 head sealed to the requester's prekey
   holding `wake-tokens`, or with no head.
4. The relay returns `200` with the head bytes, or `404` with an empty body if there was no head or no answer.
   A query whose requester goes away is forgotten at once. Query ids are random. Limits: at most 4 queries waiting per
   mailbox, 2 per token hash, 32 per source IP prefix and 16384 in all; over them, `429` `rate-limited`.
5. The requester accepts the head only if it is signed by the device it asked; otherwise §4.6 step 4 drops it.

A PC answers wake-token queries for its owner's phones only if it holds their `push-registration`, its `valid until`
has not passed, the relation is not ended, and the start-up wait of §3.5 rule 7 is done.

### 8.10 Server mailbox: `/v1/mailbox/...`

These routes exist only when the relay runs with `mailbox.enabled = true` and `/v1/capabilities` key 2 is true;
otherwise every one of them answers `404`. A relay serves the server mailbox only when its operator
enables it in the relay's configuration; it is off by default, and `/v1/capabilities` key 2 says which. The
project's public relay never enables it: it stores no files. It is for relays that people host for themselves.

| Method and path | Auth | Body | Meaning |
|---|---|---|---|
| `POST /v1/mailbox/{mailbox}/tokens` | Owner | `token-update` | Persist the token hashes accepted while offline |
| `PUT /v1/mailbox/{mailbox}/{transfer}/{n}` | `HF-Token` | One object | Store; `201`, or `507` `quota-exceeded` |
| `GET /v1/mailbox/{mailbox}` | Owner | none | `mailbox-list`: `[{1: transfer, 2: objects, 3: bytes, 4: deleted at}]` |
| `GET /v1/mailbox/{mailbox}/{transfer}/{n}` | Owner | none | The object |
| `DELETE /v1/mailbox/{mailbox}/{transfer}` | Owner | none | Delete after the ack |

Objects are stored as received (plain heads, never hold heads) and deleted at the ack or after `HOLD_TTL` (24 h by
default). The sum of the bytes of all objects of one transfer is limited by `transfer_max`; a `PUT` that would exceed
it answers `507` `quota-exceeded`. A `PUT` of an object already held keeps its first deadline, and only the token
that stored it replaces its bytes; another valid token leaves the object as it is. With a configured data directory
the objects and their deadlines survive a restart of the relay; the minute sweep deletes those past `HOLD_TTL`.

### 8.11 Presence: `HEAD /v1/presence/{mailbox}`

With `HF-Token`. `200` if the mailbox is live and has the token hash registered; `404` otherwise. A `200` carries
the header `HF-Quota-Status: {tier},{bytes left today},{resets at}` (tier is always `1`) for the bucket the
receiver's quota is counted in (§10); this is how a sender's `plan()` learns the receiver's remaining quota. Nothing else
is returned.

### 8.12 (reserved)

The relay has no reachability probe. Live frame types 9 and 10 are reserved.

A relay or a device that receives a live frame of a type that §8.4 does not define or reserves, in either
direction, MUST ignore it and keep the connection, so that a later version can add types. This holds only for a
frame that is otherwise valid: an array of two items whose first is an unsigned integer, encoded as §2.1 requires
and within 64 KiB. Anything else that does not decode, a frame of a defined type included, still ends the
connection.

### 8.13 Capabilities: `GET /v1/capabilities`

No authentication. Body `capabilities`:

| Key | Field | Meaning |
|---|---|---|
| 1 | versions | Protocol versions served; v1 is `1` |
| 2 | mailbox | Whether `/v1/mailbox/` exists |
| 3 | pow | `{1: 1 (Argon2id), 2: memory KiB, 3: iterations, 4: lanes, 5: bits}` |
| 4 | push keys | `signed-push-keys` (§11.1) |
| 5 | (reserved) | Not used |
| 6 | limits | `{1: pipe wait s, 2: quota bytes/day, 3 and 4: reserved, 5: largest transfer the server mailbox stores, bytes (only when key 2 is true)}` |
| 7 | iroh relay | URL of the `iroh-relay` of this deployment |

Clients MAY cache it for 1 hour.

### 8.14 Pairing channel: `WS /v1/pair/{nameplate}` and `WS /v1/pair/code`

Specified in §9.3.

### 8.15 Counters and limits

1. The relay keeps per-IP limits keyed by an HMAC of the IP with a daily salt, and per-token limits, in RAM.
   It answers `429` `rate-limited` before reading any body. An IPv6 address counts by its /64; when a
   table of limits is full, a new prefix counts by its /48, then its /32 (IPv4: the address, then its /24, then its
   /16), so that a flood shares an allowance with its own neighbours and prefixes already counted keep theirs. A
   request body that has not arrived within 10 seconds is refused with `400` `bad-request`.
2. Once an hour the relay writes one line with the bytes it forwarded since the last one, those of
   objects (the pipe, and the relay protocol of iroh) and those of control messages, and starts again from 0. It MUST NOT carry anything that identifies a mailbox, token, node or
   IP. There is no metrics listener in version 0.1.0.
3. Devices keep their own counters of bytes per path locally; they are never sent anywhere.

## 9. Pairing

### 9.1 Roles

The **inviter** shows the QR, makes the link or reads out the code; it is the Noise responder and SPAKE2 side B.
The **joiner** scans, opens the link or types the code; it is the Noise initiator and SPAKE2 side A.

### 9.2 QR and link

1. The inviter creates a random 16-byte nameplate and a random 32-byte psk and builds
   `invite = {1: relay origin, 2: nameplate, 3: psk, 4: expires, 5: kind}`, kind 1 own device, 2 person,
   3 folder (a person invited to one folder of a PC).
2. Kind 1 is used only in QR codes shown on a screen; links carry kind 2 or 3. A joiner MUST refuse an invite of kind
   1 that did not come from its own camera (for example one opened as a link), because a link "open this" would
   otherwise make the victim's device a member of someone else's list. The system camera opens a QR as a link, so the
   refusal says to scan it from Homeflight (`pair.scan_from_app`). Own devices also pair by code
   (§9.3).
3. The URL is `https://homeflight.app/i#` followed by base64url of the encoded invite. The QR encodes the same URL.
   The secret is only in the fragment, which browsers do not send. The page served at
   `https://homeflight.app/i` (shown when the app is not installed) MUST NOT load any third-party script or resource
   and MUST NOT read, store or send the fragment.
4. `expires` is 10 minutes after creation for QR codes and 24 hours for links. An invite is single
   use, and its inviter enforces it, whatever the relay does: once it has answered one Noise message 1 for an
   invite, the invite is dead on its side. The inviter MUST store the invite as used before it sends message 2 and
   MUST NOT start another session for it, also after a restart or a pair-watch wake (rule 6). The joiner
   MUST store the invite as used before it sends message 3 and MUST NOT answer another message 2 for it: until then
   it may try again, as when the inviter's device sleeps with its connection open. Neither message 1 nor message 2
   gives the emojis, which need the joiner's static key of message 3 (§9.4 rule 4). An attacker who holds the psk gets one try at the emojis per session (§9.6).
5. Both sides connect to `WS /v1/pair/{base64url nameplate}` on the invite's relay. The joiner MUST refuse an
   expired invite.
6. A link is usually opened when the inviter's app is not running. After making a link, the inviter leaves a pair
   watch: `POST /v1/pair/{base64url nameplate}/watch` with a `watch-request` (§8.7) whose wake token is a self wake
   token and whose `expires` is the invite's. The relay keeps it in RAM under the same limits as watches (§8.7
   rule 5). There is at most one pair watch per nameplate: the first one wins and one with another token gets `409`
   `nameplate-used`; one with the same token takes its place. When a participant connects to that nameplate's channel while the inviter is not connected, the
   relay fires the watch (§8.7 rule 3); the woken app shows its fixed text ("Your invitation has been opened") and
   connects. The watch is deleted when a second participant connects, not when it fires; if the channel closes with
   one participant only (rule 3 of §9.3), the nameplate is not burned and the watch fires again for the next
   participant, until the invite expires. It fires 3 times at most in its life, so that whoever has the link cannot make
   the inviter's device ring all day; one put again with the same token starts at 0. A desktop inviter MAY instead reconnect to the channel by itself.

### 9.3 Code and the rendezvous channel

1. The inviter connects to `WS /v1/pair/code` on its default relay. The relay allocates a free 3-digit nameplate
   (`000` to `999`) and sends `[1, {1: nameplate, 2: expires}]`, `expires` being 10 minutes later. The inviter
   draws 6 random digits and shows the 9 digits as `NNN NNN NNN`: nameplate first, then the SPAKE2 password.
2. The joiner connects to `WS /v1/pair/{NNN}` on its default relay. Codes work only on the app's default relay;
   QR codes and links name their relay.
3. The channel (for both codes and invites) accepts exactly two participants. When the second one connects the relay
   sends `[2, {}]` to both and from then on forwards each binary message of one side to the other as
   `[3, bytes]`. A third connection gets `[4, {1: nameplate-used}]` and is closed. After a session with two
   participants ends, the nameplate stays burned until it expires; a channel that never had two participants does
   not burn it. A channel closes 10 minutes after its second participant connected, or
   10 minutes after its first participant connected if no second one came (`[4, {1: expired}]`). The relay applies
   per-IP limits to allocations and connections; they are the only defence against someone taking all 1000 code
   nameplates (threat model R9). Every allocation and every join counts, in one of three separate allowances, whose
   defaults are, per /64 (IPv4: per address):
   - allocations, and joins to a code that somebody has open: 30 an hour, and 120 an hour per /48;
   - joins to a code that nobody has open (`404` before the upgrade): 30 an hour, so one /64 needs more than 32 hours
     to try the 1000 codes, and wrong codes never spend the allowance of good ones;
   - joins to an invite channel: 120 an hour, and 480 an hour per /48.

   Code channels and invite channels have separate caps, so a flood
   of one kind never stops the other. Each participant may send at most 64 MiB through a channel; beyond that its side
   is closed with `[4, {1: quota-exceeded}]`. Both sides may send at any time: the relay holds a frame it read until
   the other side's queue has room and keeps delivering the other way meanwhile.
4. Messages between participants (`pair-msg`) are `[1, SPAKE2 message]`, `[2, Noise handshake message]` and
   `[3, Noise transport message]`, each at most 65535 bytes, so a transport message carries at most 65519 bytes of
   plaintext.
5. With a code, SPAKE2 runs first: `spake2` 0.4, `Ed25519Group`, asymmetric, with identities `homeflight joiner`
   (A) and `homeflight inviter` (B) and the 6 digits as ASCII as the password. Each side sends its message as
   `[1, …]`. Then `psk = derive_key("homeflight 2026-12-13 pair psk", spake2_key)`. With a wrong password the
   inviter fails at the third Noise message, where the psk is mixed in; the joiner, which sends that message, learns
   it when the inviter's first transport message does not decrypt or the step times out. An attacker in the middle
   gets two guesses per code, one against each side. There is one attempt: on any failure both sides close and the nameplate is
   burned.

### 9.4 Noise handshake

1. Protocol name `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s`.
2. Prologue: the ASCII string `homeflight/v1/pair` followed by one zero byte and the nameplate as it appears in the
   channel path (the 22-character base64url string or the 3 digits), as ASCII.
3. Static keys are fresh X25519 keys for this session only. The identity is bound by §9.5.
4. The payload of message 1 (joiner) is exactly 32 bytes: `BLAKE3(joiner static public key)`, a commitment. The
   payloads of messages 2 and 3 MUST be empty. After message 3 the inviter MUST check that the BLAKE3 of the
   joiner's static key it received equals the commitment, and abort otherwise. The commitment travels before the psk
   is mixed in; it is the hash of a key used only in this session and reveals nothing else. Message 1 is 80 bytes:
   `e` (32), then the commitment encrypted under the key Noise derives from `e` in psk modes (32 + 16-byte tag).
   That key is computable from the message itself: the commitment is not confidential and need not be; it must be
   binding, and it is part of `h`. Message 2 is 96 bytes (`e` 32, `s` 32 + 16, empty payload 16) and message 3 is
   64 bytes (`s` 32 + 16, empty payload 16). An implementation that expects other lengths is wrong. It exists because the
   joiner sends the last handshake message: without it, the joiner could try static keys until the emojis (§9.6)
   match those of another session.
5. After the third message both sides hold the transport keys and the handshake hash `h` (32 bytes). The inviter
   has then checked that the joiner holds the psk. The joiner has not: it MUST NOT use `h` (emojis, binding) until a
   transport message from the inviter has decrypted.

### 9.5 Exchange

After the handshake (§9.4) and inside its transport, each side sends items of `pair-transport`
(`spec/cddl/pairing.cddl`).

1. Each side sends `pair-payload`: its signed card, the binding signature over the handshake hash and
   its role, the relation type (1 own device, 2 person), the relation id (chosen by the inviter and
   echoed by the joiner), the send token it issues to the other side, and optionally wake tokens and,
   from the inviter of a person, a folder grant.
2. Each side verifies the card, refuses its own identity, verifies the binding under the card's
   identity and compares the relation type with its own. Any failure ends the session.
3. Both users compare the emojis (§9.6) and confirm. Each side then sends `pair-done` with its answer.
   A second `pair-done` ends the session.
4. When both answers are true each side stores the other's card and tokens. There is no further
   message: if the last `pair-done` is lost, one side has paired and the other has not. The one whose
   user said yes MAY keep the other's card and tokens apart for a week, show nothing of it, send it its own
   card, and take the pair as made once the other side tags something with the token it was given, which it
   only does after its own yes. Otherwise the users pair again.

### 9.6 Confirmation emojis

`e = derive_key("homeflight 2026-12-13 pair emoji", h)`, `h` being the handshake hash after message 3. The first 24
bits of `e`, big-endian, give four 6-bit indexes into this table (index 0 first, left to right, top to bottom). With
the commitment of §9.4, neither side can choose `h`: an attacker in the middle matches the emojis of two sessions
with probability 2^-24 per pair of sessions. An attacker who holds the psk computes both sets itself and lets only
a match reach the screens, so its chance grows with the sessions it gets: one invite gives it one (§9.2 rule 4),
and with a code it must first guess the 6 digits, with two tries per code, one against each side (§9.3 rule 5).

```
 0 🐶  1 🐱  2 🐭  3 🐹  4 🐰  5 🦊  6 🐻  7 🐼
 8 🐨  9 🐯 10 🦁 11 🐮 12 🐷 13 🐸 14 🐵 15 🐔
16 🐧 17 🐦 18 🦆 19 🦉 20 🐴 21 🦄 22 🐝 23 🐛
24 🦋 25 🐌 26 🐞 27 🐢 28 🐍 29 🐙 30 🦀 31 🐠
32 🐬 33 🐳 34 🌵 35 🌲 36 🌻 37 🍄 38 🌙 39 ⭐
40 🔥 41 🌈 42 ❄️ 43 🍎 44 🍋 45 🍌 46 🍉 47 🍇
48 🍓 49 🥕 50 🌽 51 🥐 52 🧀 53 🍕 54 🎂 55 ⚽
56 🎸 57 🎈 58 🚲 59 🚗 60 ✈️ 61 🚀 62 ⛵ 63 🔑
```

### 9.7 Timeouts

The whole pairing MUST finish within the channel's 10 minutes; each step waits at most 60 seconds for the peer,
except the user's confirmation, which waits until the channel expires.

## 10. Relay quota

The relay limits the bytes it carries, only against abuse. Nobody pays for more: there is no paid quota and no
credential that raises it.

1. Each receiving mailbox has a daily limit, one for the pipe and `iroh-relay`'s protocol together, set in the
   relay's configuration and announced in `/v1/capabilities` key 6 (about 200 MB a day on the project's relay). It
   MUST be more than one object of 16 MiB. Each IPv6 /64 has the same limit; each IPv4 address, which
   many people may share, ten times that. For the same reason an IPv4 address may hold 200 live and pairing
   connections at once by default, and an IPv6 /64 holds 50.
2. An object is counted against the receiver's mailbox and against the IPv6 /64 or IPv4 address of its `GET`, when
   its bytes start to move. A `(transfer, n)` already counted is remembered 24 hours and not counted again. A
   repeated `(transfer_id, n)` is charged only for the bytes above the longest length already charged for it.
3. Over the limit the answer is `429` `quota-exceeded` with `retry after` until the reset. When the receiver is
   offline and no `GET` waits, the quota is judged when the `GET` arrives; if none does the answer is `409`
   `not-connected`, not `429`.
   A send larger than the limit goes in parts, day after day. After the reset the sender SHOULD go on with the
   first object not taken, since an object of yesterday is counted again; the receiver asks for one it lacks
   (`chunk-retry`). What does not fit in the 7 days that a send is kept does not arrive through the relay.
4. With `iroh-relay`'s protocol each frame of datagrams is counted whole against the mailbox of the node id it is for,
   and against the address of that node's connection there. Whatever goes again counts again: iroh's own repeats, and
   an object that starts there and ends on the pipe. Over the limit the relay drops the frames, with no answer: iroh
   takes the way for dead after some 30 seconds, and the send gets the `429` of rule 3 on the pipe. So that two devices
   can still find a direct way, which needs a few messages through the relay, it goes on passing 128 KiB, then
   nothing for 90 seconds, and so on up to a tenth of the limit more that day.
   Nothing here asks the receiver who may send to it, so what a mailbox sends this way counts too, up to ten times
   the limit for all its receivers together; over that, its frames are dropped in the same way. The acknowledgements
   of a transfer count against its sender: one over its own limit also sends badly this way, and goes to the pipe.
   A node id has two connections at most; a third is refused until one ends.
5. Counters reset at 00:00 relay time. `quota-status` on the live connection and `HF-Quota-Status` (§8.11) show
   what is left in the mailbox's bucket.

## 11. Push

### 11.1 `hf-push` keys

`signed-push-keys = signed<{1: [1..2 {1: key id, 2: age X25519 recipient, 3: not after}], 2: issued}>`, domain
`homeflight/v1/push-keys`, signed by the push-key signing key, which is kept off the server. Apps pin
that key's public half. A device MUST seal to the key with the highest id that is not past `not after`, and MUST
reject a list whose signature does not verify, whose `issued` is older than the newest `issued` it has accepted (so
that an old list cannot bring back a key rotated out after a compromise), or that has a `not after` more than 400
days after its `issued`.

### 11.2 Wake token

1. `wake-body = {1: service, 2: push token, 3: APNs topic or FCM project, 4: environment (1 production, 2 sandbox),
   5: mailbox id, 6: expires, 7: relation id, 8: minted, 9: self}`. A relation token has keys 5 and 7 and no key 9;
   a self token has key 9 (`true`) and neither 5 nor 7.
2. It is encrypted as an age object with one recipient, the X25519 recipient of the chosen `hf-push` key.
3. `wake-token = {1: key id, 2: expires, 3: that age object}`. Key 2 repeats the expiry so that the sender's
   `plan()` knows it; `hf-push` uses only the one inside.
4. A relation token wakes a device for a contact or an own device; its `expires` MUST be at most 24 hours after
   `minted`, and it names one relation. A self token is minted by a device for itself and given only
   to the relay in a watch (§8.7) or a pair watch (§9.2); its `expires` MUST be at most 7 days after `minted`, the
   longest watch. The 24-hour rule exists so that a revoked contact stops waking me; no contact ever holds a self
   token, and it names no mailbox and no relation.
5. Tokens are given in `pair-payload` key 7, in `wake-tokens` control messages on every exchange (refill on use),
   in answers to wake-token queries (§8.9), and in holder instructions.
6. A phone sends `push-registration` to its own PCs so that they can mint relation tokens for it, with a
   `valid until` at most 7 days ahead, and sends a new one whenever it is active; a PC MUST NOT mint with an expired
   one, and MUST stop minting for a relation as soon as it learns that it is revoked or ended (§3.5 rules 3 and 4).
   PCs never mint self tokens. A removed PC keeps the raw push token it was given: after an own device is removed,
   a phone asks its platform for a new push token where the platform allows it (FCM `deleteToken`) and sends the
   new one in a `push-registration`; what remains is in threat model R18.

### 11.3 `hf-push` API

`hf-push` is reachable only from `hf-relay`, on an internal network, and answers only requests the relay signs
(rule 5): `POST /push`, body
`push-request = {1: wake token, 2: notice, 3: mailbox id}`, answer `push-result = {1: outcome}`, outcome 1 sent,
2 expired, 3 rate limited, 4 undecryptable, 5 provider error, 6 wrong use. `hf-relay` sets key 3 to the path mailbox
for a wake (§8.8) and leaves it out when a watch or a pair watch fires.

1. It decrypts the token with the private key of `key id` and checks `minted ≤ now + 60 s` and `expires > now`.
   For a relation token it checks `expires ≤ minted + 24 h` and that key 3 of the request is present and equals the
   token's mailbox id; for a self token, `expires ≤ minted + 7 days` and that key 3 is absent. Every failure of
   these checks except `expires > now` is outcome 6 (wrong use), and those checks come first; outcome 2 (expired) is
   given exactly when they all pass and `expires ≤ now`. So a relation token minted more than 24 hours ago, whose
   `expires` has passed, gives 2, and one whose `expires` is more than 24 hours after its `minted` gives 6. Before
   all of these, a token that does not decrypt with the key of `key id`, or whose plaintext is not a `wake-body`
   that follows §11.2 rule 1 (bad CBOR, a missing key, or key 9 together with key 5 or 7), is outcome 4
   (undecryptable).
2. It allows at most 20 pushes per hour per `(service, push token, relation id)` for relation tokens and per
   `(service, push token)` for self tokens, and in addition at most 60 per hour per
   `(service, push token)` for all tokens together, since whoever mints chooses the relation id. It stores nothing
   else. The push token in these keys is canonical: for APNs the bytes of the hex device token (so `ab01` and
   `AB01` are one token), for FCM the registration token as is. Before anything is counted, a token whose service is
   not configured, whose topic is not one of the configured APNs topics or whose project is not the configured FCM
   project, or whose push token is malformed (APNs: hex of 1 to 100 bytes; FCM: characters other than
   `A-Z a-z 0-9 - _ : .`) is outcome 5 and no request is made. A push the provider accepted is counted. A
   push whose token the provider rejected (APNs 400 or 410; FCM 404, or 400 with an error body whose `status`
   is `INVALID_ARGUMENT` and that names the token) is counted, and that push token is then refused with
   outcome 5, without a request, for 10 s, doubling after each failure in a row up to 10 minutes, until a
   push to it succeeds. Any other failure gives the place back and starts the same back-off; a push whose
   request to the provider had not started when the deadline of rule 6 passed, or that found no credential,
   gives the place back without a back-off. The counters are in RAM, are deleted
   once they stop counting (one hour, and at most a minute more) and start empty after a restart. Each table
   holds at most a configured number of keys (100 000 by default); when it is full, a new key takes the place of
   the least recently used one that is not at its limit, so a flood of made-up tokens forgets its own first.
3. APNs: HTTP/2 to the production or sandbox host from key 4, headers `apns-push-type: alert`,
   `apns-topic: {topic}`, `apns-priority: 10`, payload
   `{"aps":{"alert":{"loc-key":"HF_WAKE"},"mutable-content":1},"hf":"{base64url notice}"}`; without a notice the
   `hf` member is absent. For a relation token (something is being sent) `aps` also holds `"sound":"arrival.wav"`,
   the file in the app's bundle; for a self token (a watch fired) it holds no `sound`.
4. FCM HTTP v1: `{"message":{"token":"{push token}","android":{"priority":"HIGH"},"data":{"hf":"{base64url
   notice}"}}}`; without a notice, `data` is `{"hf":""}`.
5. Each request carries `HF-Push-Auth: {unix time} {MAC}`, the MAC as 64 lower-case hex digits:
   `BLAKE3-keyed(secret, "homeflight/v1/push-auth\n" ‖ "POST\n" ‖ path "\n" ‖ decimal time "\n" ‖ body)`,
   where `secret` is 32 bytes shared by `hf-relay` and `hf-push` of one deployment (a file of 64 hex digits). `hf-push`
   answers `401` with an empty body, before decrypting anything, when the header is missing, the time is more than
   60 s from its clock, the MAC does not match, or the same MAC was accepted before. Production refuses to start
   without the secret, and refuses a non-loopback listen address unless the configuration says that the network
   lets only `hf-relay` in (a container network only the relay joins, the port not published).
6. `hf-push` answers within 4 s of reading the request, below the relay's 5 s. A provider call still running at
   that deadline, OAuth fetch included, is cancelled and the answer is outcome 5; such a push may still have
   reached the device, so it stays counted for rule 2. After a failed OAuth fetch, FCM pushes are outcome 5 at once
   for 5 s. Cached provider bearer tokens are aged by a monotonic clock and dropped when the provider answers
   `401` or `403` (for APNs only once the token is 20 minutes old, as Apple refuses newer ones).

### 11.4 What the device shows

The notification service extension and the FCM receiver MUST show only fixed text from the app, unless `hf` decodes
to a kind-2 head that opens with the device's own prekey, passes §4.6 and holds a `wake-notice` from a known,
non-revoked identity (for a watch notice, its own identity). Key 7 of a notice counts only when an own device signed
it; from anyone else it MUST be ignored, and the notice is of its signer. With it, the transfer is of that identity:
the device looks there for one it has already, and MUST NOT say that the guardian sends it nor how many files it
has. It names the identity only when the signer's card says that it is a guardian, and the identity is an own device
or an accepted person whose relation has not ended. Text from the server is never shown (threat
model). The notice MUST be at most 2700 bytes so that the push fits the 4 KiB payload limit after base64url;
a kind-2 head with an `age::pq` stanza is about 2.1 to 2.2 KB, as `spec/vectors/notes.json` shows.

A kind-3 head (§4.8) may be shown the same way: the extension decodes it under the same conditions, from an own
device or a known, non-revoked relation, and shows the note (its title or the start of its text, or the domain of
its link) in the notification only if the whole head, a note included, is at most 2700 bytes. If it is larger, it
shows the fixed text and the app fetches the note when it opens. A note shown in a notification triggers no action.

## 12. Error codes

Relay errors are `relay-error = {1: code, 2: retry after seconds, 3: relay time}`; key 3 is sent with
`auth-failed` (§8.3). Control `error` messages (§7) and the pairing
channel (`[4, {1: code}]`) use the same numbers. The table is open (§2.2 rule 4): a code not listed here is
kept as the number received and encoded back the same, and shown as "other reason".

| Code | Name | HTTP | Meaning |
|---|---|---|---|
| 1 | bad-request | 400 | Malformed CBOR, wrong types, or a limit of §13 exceeded |
| 2 | unsupported-version | 400 | Suite, path version or ALPN not supported |
| 3 | critical-unknown | 400 | A key in `crit` is unknown (§2.2) |
| 4 | auth-failed | 401 | Owner signature, live hello or MAC invalid |
| 5 | not-found | 404 | Sent only where §8 does not require an empty `404` |
| 6 | not-connected | 409 | The receiver did not come within the wait (§8.6) |
| 7 | rate-limited | 429 | Per-IP, per-token or per-mailbox limit |
| 8 | quota-exceeded | 429 (507 on the mailbox) | Daily quota spent; `retry after` gives the reset |
| 9 | too-large | 413 | Declared length above the limit |
| 10 | pow-required | — | Live hello without registration for an unknown mailbox |
| 11 | pow-invalid | 400 | Proof of work invalid or stale |
| 12 | (reserved) | — | Not used |
| 13 | attestation-failed | — | The device attestation was not accepted. Named only: nothing in version 1 sends it |
| 14 | unlicensed | — | The store did not say the app is licensed. Named only: nothing in version 1 sends it |
| 15 | expired | 410 | Wake token, invite, challenge or watch expired |
| 16 | replay | 400 | A single-use value was used twice |
| 17 | nameplate-used | 409 (pair watch only) | The pairing channel already has two participants or was used; over HTTP only for a second pair watch (§9.2) |
| 18 | (reserved) | — | §8.12 |
| 19 | peer-gone | 502 | The other side of a pipe went away |
| 20 | push-failed | 502 | `hf-push` or the push provider failed |
| 21 | rejected | — | Control: an envelope was refused (§4.6); the reason is not given |
| 22 | internal | 500 | Unexpected failure; no detail |

Errors MUST NOT carry text, identifiers or anything that tells which internal check failed beyond the code.

## 13. Limits when decoding

| Item | Limit |
|---|---|
| Any CBOR item | Nesting depth 16, counting items embedded in byte strings (at most 4 levels of embedding); maps at most 64 entries; arrays at most 16384 elements or the schema's limit; `time` below 2^40 |
| Head (object 0), hold head included | 4 MiB |
| Manifest plaintext | 3 MiB |
| Chunk object | 16 MiB + 16 KiB |
| Chunks per transfer | 16384 |
| Files per transfer | 4096 |
| File name, file media type | 255 bytes, 127 bytes |
| Card | 8 KiB; device name 64 bytes, relay origin 256 bytes, prekey `age` recipient 4096 bytes |
| Device list (reserved) | Not used |
| Signed list operation | 12 KiB (a card, 32 parents and the other fields, with room) |
| `device-list-update` (reserved) | Not used |
| Hold instructions (`signed-hold`) | 16 KiB (a card, a wake token and seven small fields, with room) |
| Note (kind 3) | text 65536 bytes (64 KiB), URL 4096 bytes, title 256 bytes |
| Control maps | `guardians` 8 cards; `wake-notice` media type 64 bytes; `push-registration` topic 255 bytes and valid until at most issued + 7 days; folder label of a grant 64 bytes; `folders` 64 entries and label 1 to 64 bytes |
| Relays per card | 4 |
| Wake tokens per message | 8 (4 in pairing) |
| Wake token | 2 KiB: a `wake-body` at its field maxima (827 bytes) sealed with age, with room for the age header |
| Push notice | 2700 bytes |
| Live WebSocket message | 64 KiB |
| Token hashes per mailbox / per message | 4096 / 1024 |
| Watches | 16 per token hash, 64 per IPv6 /64, 256 per IPv6 /48, 640 per IPv4 address, `WATCH_MAX` (16384) in total |
| Pairing message | 65535 bytes (65519 of Noise plaintext); a fragmented `pair-transport` item at most 1 MiB |
| iroh object header | 256 bytes |
| iroh `pull-request` and `pull-done` (reserved) | 256 bytes each: like the object header, a single CBOR item on a stream (§6.2 rule 7); each carries one small field |
| Chunk retries | 3 per chunk, 64 indexes per message |
| Clock skew | 60 s for owner requests, except that the `GET` of a pipe may be 10 minutes old (§8.3); 48 h for manifests and prekeys |
| Replay memory | 30 days for `(sender, transfer_id)`; 24 h for counted pipe objects |
| Proof of work a device accepts | `m ≤ 65536` KiB, `t ≤ 3`, `p = 1`, `bits ≤ 12` |
| `forward` head | 64 KiB |
| `query-reply` head | 60 KiB |
| Push token | 512 bytes; a `wake-body` with a longer one does not decode (§11.3 rule 1, outcome 4) |
| Invite | 512 bytes encoded (the largest without unknown keys is about 330, so it still fits a QR code) |
| Pairing frames | 65600 peer bytes in a `pair-relay-frame`; 65000 bytes in a `pair-fragment` |
| Push keys and `hf-push` | `signed-push-keys` 16 KiB; a key's `not after` at most `issued` + 400 days; `push-request` and `push-result` 4812 bytes (a wake token, a notice and 64 bytes) |
| Wake token lifetime | 24 h for a relation token, 7 days for a self token, from `minted` (§11.2 rule 4) |
| Relay API | Request target (path and query) 256 bytes; registration challenge 16 to 64 bytes; proof-of-work memory at least 8 KiB; `registration` 512 bytes; `relay-error`, `quota-status`, `pow-params`, `pow-solution` and `watch-created` 256 bytes each; `capabilities` 18 KiB (the push keys and 2 KiB), 8 versions, iroh-relay URL 256 bytes; `watch-request` and `wake-request` 4812 bytes; `mailbox-list` 4096 items and 262152 bytes |

A decoder MUST check a length before allocating for it and MUST reject the message when a limit is exceeded. The
limit of a signed item (card, prekey, list operation, hold instructions, push keys) applies
wherever the item is embedded, and its length is checked before its body is decoded. A control map is decoded with
the depth and embedding left at manifest key 14 (§2.1 rule 4): 14 levels and 3 embeddings.

`spec/vectors/limits.json` has, for each limit above that a decoder enforces and that no other file tests, an item
exactly at the limit (accepted) and one just past it (rejected). Not there: the relation wake token and push key
lifetimes, tested in `wake-token.json`; the request target and the `mailbox-list` byte size, which no valid item
reaches (the longest route is about 110 bytes; 4096 items are at most 262152 bytes by construction); and the rows
that were in this section before, tested in their own families.

## 14. Domain separation registry

Signature domains (§2.3), each followed by one zero byte in the signed message:

| Domain | Signer | Signed bytes |
|---|---|---|
| `homeflight/v1/prekey` | Identity | `prekey` body |
| `homeflight/v1/card` | Identity | `card` body |
| `homeflight/v1/list-op` | — | Reserved, not used |
| `homeflight/v1/manifest` | Sender identity | `manifest` body |
| `homeflight/v1/hold` | Sender identity | `hold-instructions` body |
| `homeflight/v1/pair-bind` | Identity | `h` (32 bytes) followed by the role byte |
| `homeflight/v1/relay-request` | Mailbox key | `cbor(owner-request-tbs)` |
| `homeflight/v1/live-hello` | Mailbox key | `cbor(live-hello-tbs)` |
| `homeflight/v1/node-proof` | iroh node key | `cbor(live-hello-tbs)` in `hello` |
| `homeflight/v1/quota-live` | — | Reserved, not used |
| `homeflight/v1/quota-use` | — | Reserved, not used |
| `homeflight/v1/delegation` | — | Reserved, not used |
| `homeflight/v1/reg-voucher` | — | Reserved, not used |
| `homeflight/v1/quota-voucher` | — | Reserved, not used |
| `homeflight/v1/push-keys` | Offline push-key signing key | `push-keys` body |

The iroh node key also signs iroh's own handshakes; those never start with `homeflight/v1/node-proof` and a zero
byte, so the two kinds of signature cannot be taken for each other. `hello` key 7 is required, so every process that
opens `/v1/live` MUST hold the node key.

BLAKE3 `derive_key` contexts (§2.4):

| Context | Input | Output |
|---|---|---|
| `homeflight 2026-12-13 device id` | Identity public key | First 16 bytes: device id |
| `homeflight 2026-12-13 mailbox id` | Mailbox public key | First 16 bytes: mailbox id |
| `homeflight 2026-12-13 relay token` | Send token | The value a sender shows the relay in `HF-Token` |
| `homeflight 2026-12-13 send token hash` | Relay token | Token hash registered at the relay |
| `homeflight 2026-12-13 sender tag` | Send token | Key for the sender tag MAC |
| `homeflight 2026-12-13 introduce tag` | — | Reserved, not used |
| `homeflight 2026-12-13 direct mac` | — | Reserved, not used |
| `homeflight 2026-12-13 pair psk` | SPAKE2 key | Noise psk for code pairing |
| `homeflight 2026-12-13 pair emoji` | Noise handshake hash | Emoji indexes |
| `homeflight 2026-12-14 list digest` | — | Reserved, not used |
| `homeflight 2026-12-16 prekey reply` | Send token of the pair | XChaCha20-Poly1305 key of the sealed prekey reply (§8.9) |

The pairing commitment (§9.4) is plain `BLAKE3` of a 32-byte X25519 key that is not used for anything else.

Other separators: the Argon2id associated data `homeflight/v1/pow`; the Noise prologue `homeflight/v1/pair`; the
SPAKE2 identities `homeflight joiner` and `homeflight inviter`; the ALPN `homeflight/1`; the WebSocket subprotocol
`homeflight.v1`.

## 15. Versioning

1. The protocol version appears in the relay paths (`/v1/`), the ALPN (`homeflight/1`), the WebSocket subprotocol,
   the envelope `suite` and the domain strings. A change that old implementations cannot ignore needs a new value in
   the affected place.
2. Within version 1, new fields are added only as new map keys. If old decoders may ignore them, they are added
   plainly; if not, they are listed in `crit` (§2.2).
3. A new payload kind is announced in the card's `features`; senders send it only to devices that list it, and
   receivers answer unknown ones with `unsupported` (§7.3).
4. A relay announces the versions it serves in `/v1/capabilities`. The apps accept two `hf-push` keys
   during a rotation.
5. Implementations MUST interoperate with the two previous releases.
6. A closed enumeration in a required field (a payload kind, a control type, a list action, a relation type, the
   service of a wake token, `suite`) makes its message invalid when the value is unknown (§2.2 rule 4), so version
   1 cannot receive a new value of one. A new value is added only with a new version, or as a new optional key that
   old decoders ignore while the old key keeps a value they know. The open enumerations of §2.2 rule 4 (`platform`,
   `wake`, the decline and cancel reasons, the error code, which is also the code of a closed pairing channel) take
   new values within version 1: an old decoder keeps the number and shows it as "other".

## 16. Decisions

The reasons of some choices of this document:

1. **Integer map keys and `crit`.** Extensible maps use integer keys; key 0 lists critical keys (§2.2), in the style
   of COSE's `crit`. Any other unknown field is ignored.
2. **Signed bytes.** Signatures cover the received bytes inside `signed<T>`, never a re-encoding, with
   `domain || 0x00` prefixed (§2.3).
3. **All derivations and MACs are BLAKE3** (`derive_key` and `keyed_hash`), not HKDF, to use one primitive. Every
   input is high-entropy key material or a public key and every context is a fixed, unique string. HKDF is
   only what the Noise library uses internally.
4. **The `hf-push` sealed box is age with an X25519 recipient**, since age is used for everything else.
5. **Ids derived from keys.** `device-id` and `mailbox-id` are the first 16 bytes of a BLAKE3 derivation of the key,
   so that nobody can claim someone else's mailbox id after a relay restart.
6. **Sender tag in the header** (§4.2). The header does not say who sends; a per-transfer MAC keyed by the send token lets the receiver find the relation
   without adding a stable identifier.
7. **Control messages are kind-2 envelopes**, signed through the manifest and encrypted like any envelope, also on
   live paths. Nothing in clear names the transfer they refer to, so a relay cannot link the two mailboxes of an
   acknowledged pipe send; holders get their own signed `ack` or `cancel` (§5.2 rule 5).
8. **Freshness.** The ±48 h rule applies to `created` in the future and to `expires` in the past; a held
   envelope may legitimately be days old, bounded by the age rule (`expires ≤ prekey_created + 14 days`) and by the
   longest wait (`expires - created ≤ 7 days`).
9. **Body layout.** The files are concatenated, padded with Padmé as a whole, and cut into 16 MiB pieces; the
   manifest is padded with Padmé too, so that the number and names of the files do not show in its size.
10. **File names are a single path component**; folders are not sent in v1.
11. (reserved)
12. (reserved)
13. **Noise suite `Noise_XXpsk3_25519_ChaChaPoly_BLAKE2s`**, with fresh static keys; message 1 carries only a
    commitment to the joiner's static key and the other payloads are empty; the identity is bound by a signature
    over the handshake hash with a role byte.
14. **SPAKE2 asymmetric** with fixed identities; psk derived from the SPAKE2 key with BLAKE3.
15. **Codes only on the default relay**; the relay allocates the 3-digit nameplate.
16. **Four emojis from a fixed 64-emoji table**, derived from the final handshake hash, which neither side can choose
    thanks to the commitment of §9.4.
17. **Proof of work as asymmetric Argon2id** (many cheap evaluations, one to verify), default 4 MiB, 1 pass,
    7 bits, so that the relay does not spend a second of CPU per registration.
18. (Removed with quota vouchers; the number is kept.)
19. **Pipe answers `404` when the relay cannot check the token** (mailbox offline and not woken), the same `404` as an
    unknown mailbox, so that it does not tell one from the other; `409` is kept for "accepted but the receiver did not come within
    50 seconds".
20. **A pipe `GET` may come first** and name the token hash it expects (`HF-Token-Hash`), so that the NSE, which has
    no live connection, can receive.
21. **Watches fire through `hf-push`** with the watcher's self wake token (no mailbox, no relation, valid up to 7
    days) and a notice it sealed to itself; there is no live notification of a watch.
22. **Queries for wake tokens and cards** (`GET /v1/wake-token/…`, `GET /v1/card/…`) are forwarded to the live
    device and answered with a kind-2 head sealed to the requester, so that the relay never sees a card or a name.
23. **Holder instructions carry the target's signed card**, which gives the holder the relays, node id and
    reachability it needs; the server mailbox needs no outer seal because the path already addresses the mailbox.
24. **Rate key of `hf-push`** is `(service, push token, relation id)` (and `(service, push token)` for self tokens),
    so that minting a new token does not reset the limit of 20 per hour.
25. **A person relation is between the two paired devices**; other own devices learn it through `relation-sync` to
    hold, mint wake tokens and register the token. Contacts learn my guardian PCs from `guardians`; a signed list
    of devices and its removal notices are reserved. When the paired device is removed the relation
    ends; no other own device inherits it (§3.5).
26. (reserved)
27. (reserved)
28. **The sender learns the receiver's remaining quota** from the `HF-Quota-Status` header of a successful
    presence check (§8.11) and from a `429` on the `PUT`; when the receiver is offline it is unknown (`None` in
    `plan()`'s `QuotaView`). The relay already knows the bucket, and only token holders see it.
29. **Relay token** (§8.2): the relay sees a value derived from the send token, never the token, so that whoever
    controls the relay cannot forge sender tags.
30. **Self wake tokens** (§11.2) for watches and pair watches; relation tokens keep the 24-hour rule.
31. **Relation revocations are terminal tombstones** shared among own devices and compared on reconnect (§3.5).
32. **Limits** of §13 (manifest 3 MiB, 4096 files, 16384 chunks, 2700-byte notices, and the others) bound the
    memory and the work that anybody can make a device or the relay spend.

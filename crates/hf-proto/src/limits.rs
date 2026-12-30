//! Decoding limits of wire.md §13 (and the fixed sizes of §2.1, §4 and §6 they rest on).

/// Nesting depth of any CBOR item, counting items embedded in byte strings.
pub const MAX_DEPTH: u32 = 16;
/// Levels of `bstr .cbor` embedding nested inside one another (§2.1 rule 4).
pub const MAX_EMBEDDING: u32 = 4;
/// Entries in one map.
pub const MAX_MAP_ENTRIES: u64 = 64;
/// Elements in one array, when the schema allows fewer this is lowered.
pub const MAX_ARRAY_ELEMENTS: u64 = 16384;
/// Keys listed in one `crit` (`crit = [1*16 uint]`: an empty `crit` is malformed).
pub const MAX_CRIT_KEYS: u64 = 16;
/// Every `time` is below this (2^40).
pub const TIME_LIMIT: u64 = 1 << 40;

/// Head (object 0), hold head included.
pub const HEAD_MAX: u64 = 4 * 1024 * 1024;
/// Manifest plaintext, padding included.
pub const MANIFEST_PLAINTEXT_MAX: u64 = 3 * 1024 * 1024;
/// Plaintext size of every chunk but the last (§4.4); also manifest key 11.
pub const CHUNK_SIZE: u64 = 16 * 1024 * 1024;
/// Encrypted chunk object.
pub const CHUNK_OBJECT_MAX: u64 = CHUNK_SIZE + 16 * 1024;
/// Chunks per transfer.
pub const CHUNKS_PER_TRANSFER: u64 = 16384;
/// Files per transfer.
pub const FILES_PER_TRANSFER: u64 = 4096;
/// File name, in bytes.
pub const FILE_NAME_MAX: u64 = 255;
/// Media type of a file entry, in bytes.
pub const MEDIA_TYPE_MAX: u64 = 127;
/// Text of a kind-3 note, in bytes (§4.8).
pub const NOTE_TEXT_MAX: u64 = 64 * 1024;
/// URL of a kind-3 note, in bytes (§4.8).
pub const NOTE_URL_MAX: u64 = 4096;
/// Title of a kind-3 note, in bytes (§4.8).
pub const NOTE_TITLE_MAX: u64 = 256;
/// Encoded card.
pub const CARD_MAX: u64 = 8 * 1024;
/// Device name in a card, in bytes.
pub const DEVICE_NAME_MAX: u64 = 64;
/// Relay origin in a card, in bytes.
pub const RELAY_ORIGIN_MAX: u64 = 256;
/// `age` recipient string of a prekey, in bytes.
pub const AGE_RECIPIENT_MAX: u64 = 4096;
/// Folder label of a grant, in bytes.
pub const GRANT_LABEL_MAX: u64 = 64;
/// Folders in a `folders` control (§7.2 type 24).
pub const FOLDERS_MAX: u64 = 64;
/// Label of a folder in a `folders` control, in bytes (§7.2 type 24).
pub const FOLDER_LABEL_MAX: u64 = 64;
/// Relays per card.
pub const RELAYS_PER_CARD: u64 = 4;
/// Wake tokens per message.
pub const WAKE_TOKENS_PER_MESSAGE: u64 = 8;
/// Wake tokens per pairing message.
pub const WAKE_TOKENS_PER_PAIRING: u64 = 4;
/// Encoded wake token: a `wake-body` at its field maxima (827 bytes) sealed with age fits with room for
/// the age header and its grease stanza.
pub const WAKE_TOKEN_MAX: u64 = 2048;
/// Push notice.
pub const PUSH_NOTICE_MAX: u64 = 2700;
/// Live WebSocket message.
pub const LIVE_MESSAGE_MAX: u64 = 64 * 1024;
/// Token hashes per mailbox.
pub const TOKEN_HASHES_PER_MAILBOX: u64 = 4096;
/// Token hashes per message.
pub const TOKEN_HASHES_PER_MESSAGE: u64 = 1024;
/// Watches per token hash.
pub const WATCHES_PER_TOKEN_HASH: u64 = 16;
/// Watches per source IP.
pub const WATCHES_PER_IP: u64 = 64;
/// Watches in total (`WATCH_MAX`).
pub const WATCH_MAX: u64 = 16384;
/// Pairing message.
pub const PAIRING_MESSAGE_MAX: u64 = 65535;
/// Noise plaintext of a pairing message.
pub const PAIRING_PLAINTEXT_MAX: u64 = 65519;
/// A fragmented `pair-transport` item.
pub const PAIR_TRANSPORT_ITEM_MAX: u64 = 1024 * 1024;
/// Direct server header block.
pub const DIRECT_HEADER_MAX: u64 = 8 * 1024;
/// iroh object header.
pub const OBJECT_HEADER_MAX: u64 = 256;
/// Retries per chunk.
pub const CHUNK_RETRIES: u64 = 3;
/// Chunk indexes per `chunk-retry`.
pub const CHUNK_RETRY_INDEXES: u64 = 64;
/// Clock skew for owner requests and the direct MAC, in seconds.
pub const CLOCK_SKEW_REQUEST: u64 = 60;
/// How old the signature of a pipe `GET` may be, in seconds: the system may start it late.
pub const PIPE_GET_SIGNATURE_LIFE: u64 = 600;
/// Clock skew for manifests and prekeys, in seconds (48 h).
pub const CLOCK_SKEW_MANIFEST: u64 = 48 * 3600;
/// Longest wait between a manifest's `created` and `expires` (§4.6 step 6), in seconds.
pub const MAX_WAIT: u64 = 7 * 24 * 3600;
/// Longest time from a prekey's `created` to a manifest's `expires` (age rule, §4.6 step 6), in seconds.
pub const PREKEY_AGE_MAX: u64 = 14 * 24 * 3600;
/// Replay memory for `(sender, transfer_id)`, in seconds.
pub const REPLAY_TRANSFER: u64 = 30 * 24 * 3600;
/// Replay memory for direct MAC nonces, in seconds.
pub const REPLAY_DIRECT_NONCE: u64 = 120;
/// Replay memory for charged pipe objects, in seconds.
pub const REPLAY_PIPE_OBJECT: u64 = 24 * 3600;
/// Proof of work a device accepts: memory in KiB.
pub const POW_M_MAX: u64 = 65536;
/// Proof of work a device accepts: iterations.
pub const POW_T_MAX: u64 = 3;
/// Proof of work a device accepts: parallelism.
pub const POW_P: u64 = 1;
/// Proof of work a device accepts: difficulty bits.
pub const POW_BITS_MAX: u64 = 12;
/// `query-reply` head.
pub const QUERY_REPLY_HEAD_MAX: u64 = 60 * 1024;
/// Push token.
pub const PUSH_TOKEN_MAX: u64 = 512;
/// Guardian cards per `guardians` control (§7.2 type 19).
pub const GUARDIANS_PER_MESSAGE: u64 = 8;
/// Media type of a `wake-notice`, in bytes (§7.2 type 13).
pub const NOTICE_MEDIA_TYPE_MAX: u64 = 64;
/// APNs topic or FCM project id of a `push-registration`, in bytes (§7.2 type 14).
pub const PUSH_TOPIC_MAX: u64 = 255;
/// Longest time from a `push-registration`'s `issued` to its `valid until`, in seconds (§7.2 type 14).
pub const PUSH_REGISTRATION_MAX_VALID: u64 = 7 * 24 * 3600;
/// Encoded `signed-hold`: a card, a wake token and seven small fields, with room.
pub const HOLD_MAX: u64 = 16 * 1024;

/// Encoded invite (§9.2).
pub const INVITE_MAX: u64 = 512;
/// Peer bytes in a `pair-relay-frame` (`pairing.cddl`).
pub const PAIR_RELAY_BYTES_MAX: u64 = 65600;
/// One piece of a `pair-fragment` (§9.5 rule 7).
pub const PAIR_FRAGMENT_MAX: u64 = 65000;
/// Encoded `signed-push-keys` (§11.1).
pub const PUSH_KEYS_MAX: u64 = 16 * 1024;
/// Longest time from a push-key list's `issued` to a key's `not after`, in seconds (§11.1).
pub const PUSH_KEY_MAX_LIFE: u64 = 400 * 24 * 3600;
/// Encoded `push-request` and `push-result` (§11.3).
pub const PUSH_REQUEST_MAX: u64 = WAKE_TOKEN_MAX + PUSH_NOTICE_MAX + 64;
/// Longest time from a relation wake token's `minted` to its `expires`, in seconds (§11.2 rule 4).
pub const RELATION_WAKE_TOKEN_LIFE: u64 = 24 * 3600;
/// Longest time from a self wake token's `minted` to its `expires`, in seconds (§11.2 rule 4).
pub const SELF_WAKE_TOKEN_LIFE: u64 = 7 * 24 * 3600;

/// Proof of work: the least memory a relay may ask, KiB (`relay.cddl`).
pub const POW_M_MIN: u64 = 8;
/// Registration challenge, shortest (`relay.cddl`).
pub const REG_CHALLENGE_MIN: u64 = 16;
/// Registration challenge, longest (`relay.cddl`).
pub const REG_CHALLENGE_MAX: u64 = 64;
/// Encoded `registration` (§8.5).
pub const REGISTRATION_MAX: u64 = 512;
/// Encoded small fixed-layout bodies: `relay-error`, `quota-status`, `pow-params`, `pow-solution`,
/// `watch-created`.
pub const RELAY_SMALL_MAX: u64 = 256;
/// Encoded `capabilities` (§8.13): the push keys and a few small fields.
pub const CAPABILITIES_MAX: u64 = PUSH_KEYS_MAX + 2048;
/// Encoded `watch-request` and `wake-request` (§8.7, §8.8): a wake token and a notice.
pub const WATCH_REQUEST_MAX: u64 = WAKE_TOKEN_MAX + PUSH_NOTICE_MAX + 64;
/// Items of a `mailbox-list` (§8.10).
pub const MAILBOX_LIST_ITEMS: u64 = 4096;
/// Encoded `mailbox-list` (§8.10): each item is at most 64 bytes.
pub const MAILBOX_LIST_MAX: u64 = MAILBOX_LIST_ITEMS * 64 + 8;
/// Versions listed in `capabilities` key 1 (`relay.cddl`).
pub const RELAY_VERSIONS_MAX: u64 = 8;
/// iroh-relay URL in `capabilities` key 7, in bytes (`relay.cddl`).
pub const IROH_RELAY_URL_MAX: u64 = 256;
/// A path with its query, as `hf-relay` parses it (§8): the longest route is about 110 bytes.
pub const RELAY_PATH_MAX: u64 = 256;

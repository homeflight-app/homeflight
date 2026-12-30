//! `on_push`: notices sealed here, on homes that never touch the network.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use hf_core::Error;
use hf_core::api::{Core, PushShown, push_shown};
use hf_core::replies::{Finished, Received};
use hf_core::state::{self, Device, FileStore, PairKind, Relay, State, Store};
use hf_core::vault::{FileVault, KeyVault};
use hf_crypto::envelope::{FileMeta, PrekeySecret, Seal, Sealer, TagKey, seal_control, seal_note};
use hf_crypto::keys::{IdentityKey, Signer};
use hf_crypto::verify;
use hf_proto::common::{Ext, Id16, Verified};
use hf_proto::control::{Cancel, WakeNotice};
use hf_proto::envelope::header::Head;
use hf_proto::envelope::note::Note;
use hf_proto::identity::prekey::Prekey;
use tempfile::TempDir;

use super::common::options;

pub const PAIRED: [u8; 16] = [7; 16];
const SELF: [u8; 16] = [9; 16];
pub const TRANSFER: Id16 = [5; 16];

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn vault(home: &Path) -> Arc<dyn KeyVault> {
    Arc::new(FileVault::new(home.join("master.key")))
}

pub struct Phone {
    tmp: TempDir,
    pub peer: IdentityKey,
}

impl Phone {
    /// A home with a relay nobody answers at and one paired device, "Desk".
    pub fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let phone = Phone {
            tmp,
            peer: IdentityKey::from_seed(&[3; 32]),
        };
        drop(Core::open(options(&phone.home()).0).unwrap());
        phone.change(|state| {
            state.name = "My phone".into();
            state.relay = Some(Relay {
                url: "http://127.0.0.1:9".into(),
                dev: true,
                pin_cert: None,
            });
            state.self_token = hex::encode(SELF).into();
            state.devices.push(Device {
                identity: hex::encode(phone.peer.public()),
                name: "Desk".into(),
                issued: hex::encode(PAIRED),
                ..Device::default()
            });
        });
        phone
    }

    pub fn home(&self) -> PathBuf {
        self.tmp.path().join("home")
    }

    fn store(&self) -> FileStore {
        FileStore::new(self.home(), vault(&self.home()))
    }

    fn state(&self) -> State {
        self.store().load().unwrap()
    }

    pub fn change(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state();
        change(&mut state);
        self.store().save(&state).unwrap();
    }

    pub async fn shown(&self, payload: &[u8]) -> PushShown {
        push_shown(self.home(), vault(&self.home()), payload.to_vec()).await
    }

    /// The prekey a sender seals to.
    pub fn prekey(&self) -> Verified<Prekey> {
        self.prekey_of(&self.own_key())
    }

    /// This home's prekey as one of the device that holds `owner` would be.
    pub fn prekey_of(&self, owner: &IdentityKey) -> Verified<Prekey> {
        let entry = &self.state().prekeys[0];
        let secret = PrekeySecret::from_secret(&entry.secret).unwrap();
        let prekey = Prekey {
            identity: owner.public(),
            created: entry.created,
            recipient: secret.recipient(),
            ..Prekey::default()
        };
        verify::prekey(owner.sign(prekey), now()).unwrap()
    }

    fn own_key(&self) -> IdentityKey {
        state::identity_key(&self.state()).unwrap()
    }
}

fn wake(fetch: u64) -> Vec<u8> {
    WakeNotice {
        transfer: TRANSFER,
        files: 3,
        bytes: 4096,
        fetch,
        media_type: Some("image/png".into()),
        sender: None,
        ext: Ext::default(),
    }
    .encode()
}

pub fn seal<'a>(
    key: &'a IdentityKey,
    to: &'a Verified<Prekey>,
    token: [u8; 16],
    expires: u64,
) -> Seal<'a> {
    Seal {
        key,
        to,
        tag_key: TagKey::Token(token),
        created: expires - 3600,
        expires,
    }
}

fn sealed(key: &IdentityKey, to: &Verified<Prekey>, token: [u8; 16], control: Vec<u8>) -> Vec<u8> {
    seal_control(&seal(key, to, token, now() + 3600), control)
        .unwrap()
        .head
}

/// A notice from the paired device.
fn from_desk(phone: &Phone, fetch: u64) -> Vec<u8> {
    sealed(&phone.peer, &phone.prekey(), PAIRED, wake(fetch))
}

fn notice(from: &str, fetch: bool, tap: bool) -> PushShown {
    PushShown::Notice {
        from: from.into(),
        count: 3,
        bytes: 4096,
        fetch,
        tap,
        mine: false,
        photos: true,
    }
}

#[tokio::test]
async fn a_notice_from_a_paired_device_is_shown() {
    let phone = Phone::new();
    for (how, fetch, tap) in [(1, false, false), (2, true, false), (4, false, true)] {
        let shown = phone.shown(&from_desk(&phone, how)).await;
        assert_eq!(shown, notice("Desk", fetch, tap), "how {how}");
    }
    phone.change(|s| s.devices[0].label = "Work".into());
    let shown = phone.shown(&from_desk(&phone, 2)).await;
    assert_eq!(shown, notice("Work", true, false));
    assert!(!format!("{shown:?}").contains("Work"));
}

#[tokio::test]
async fn a_notice_from_a_removed_or_unknown_device_shows_the_fixed_text() {
    let phone = Phone::new();
    let payload = from_desk(&phone, 2);
    let stranger = IdentityKey::from_seed(&[4; 32]);
    let other = sealed(&stranger, &phone.prekey(), PAIRED, wake(2));
    assert_eq!(phone.shown(&other).await, PushShown::Fixed);
    let wrong_tag = sealed(&phone.peer, &phone.prekey(), [8; 16], wake(2));
    assert_eq!(phone.shown(&wrong_tag).await, PushShown::Fixed);
    phone.change(|s| s.devices[0].kind = PairKind::Person);
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
    phone.change(|s| s.devices.clear());
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
}

#[tokio::test]
async fn a_notice_sealed_for_another_device_shows_the_fixed_text() {
    let (phone, other) = (Phone::new(), Phone::new());
    let payload = from_desk(&other, 2);
    assert_eq!(other.shown(&payload).await, notice("Desk", true, false));
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
    // This device's prekey, but another device as recipient.
    let to = phone.prekey_of(&IdentityKey::from_seed(&[1; 32]));
    let payload = sealed(&phone.peer, &to, PAIRED, wake(2));
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
}

#[tokio::test]
async fn a_notice_from_oneself_for_no_listed_send_shows_the_fixed_text() {
    let phone = Phone::new();
    let own = phone.own_key();
    let payload = sealed(&own, &phone.prekey(), SELF, wake(1));
    // The shown case needs a listed send: `push_watch.rs`.
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
    let tagged_as_peer = sealed(&own, &phone.prekey(), PAIRED, wake(1));
    assert_eq!(phone.shown(&tagged_as_peer).await, PushShown::Fixed);
    for (stored, token) in [
        (String::new(), [0; 16]),
        ("00".repeat(16), [0; 16]),
        ("zz".into(), SELF),
    ] {
        phone.change(|s| s.self_token = stored.clone().into());
        let payload = sealed(&own, &phone.prekey(), token, wake(1));
        assert_eq!(phone.shown(&payload).await, PushShown::Fixed, "{stored}");
    }
}

#[tokio::test]
async fn an_expired_notice_shows_the_fixed_text() {
    let phone = Phone::new();
    let (to, ago) = (phone.prekey(), now() - 60);
    let expired = seal_control(&seal(&phone.peer, &to, PAIRED, ago), wake(2)).unwrap();
    assert_eq!(phone.shown(&expired.head).await, PushShown::Fixed);
}

#[tokio::test]
async fn a_notice_of_a_received_transfer_shows_the_fixed_text() {
    let phone = Phone::new();
    let payload = from_desk(&phone, 2);
    let mut finished = Finished {
        transfer: TRANSFER,
        sender: [1; 32],
        manifest_hash: [0; 32],
        at: now(),
        dir: PathBuf::new(),
    };
    let mut received = Received::open(&phone.home(), now()).unwrap();
    received.add(finished.clone()).unwrap();
    let shown = phone.shown(&payload).await;
    assert_eq!(shown, notice("Desk", true, false), "another sender's");
    finished.sender = phone.peer.public();
    received.add(finished).unwrap();
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
    let list = phone.home().join("received.json");
    fs::write(&list, b"{not json").unwrap();
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed, "unreadable");
    assert_eq!(fs::read(&list).unwrap(), b"{not json");
}

#[tokio::test]
async fn only_a_wake_notice_is_shown() {
    let phone = Phone::new();
    let to = phone.prekey();
    let cancel = Cancel {
        transfer: TRANSFER,
        reason: 1,
        ext: Ext::default(),
    };
    let control = sealed(&phone.peer, &to, PAIRED, cancel.encode());
    assert_eq!(phone.shown(&control).await, PushShown::Fixed);
    let note = Note::Text {
        text: "hello".into(),
        title: None,
        ext: Ext::default(),
    };
    let note = seal_note(&seal(&phone.peer, &to, PAIRED, now() + 3600), note).unwrap();
    assert_eq!(phone.shown(&note.head).await, PushShown::Fixed);
    let file = FileMeta {
        name: "a".into(),
        size: 1,
        media_type: "text/plain".into(),
        modified: now(),
    };
    let seal = seal(&phone.peer, &to, PAIRED, now() + 3600);
    let mut files = Sealer::files(seal, vec![file], None).unwrap();
    let mut sink = |_: u64, _: &[u8]| Ok(());
    files.write(b"a", &mut sink).unwrap();
    let files = files.finish(&mut sink).unwrap();
    assert_eq!(phone.shown(&files.head).await, PushShown::Fixed);
}

#[tokio::test]
async fn garbage_shows_the_fixed_text() {
    let phone = Phone::new();
    let payload = from_desk(&phone, 2);
    for garbage in [&[][..], &[0xff; 100], &[0xa2; 2700], &[0; 2701]] {
        assert_eq!(phone.shown(garbage).await, PushShown::Fixed);
    }
    // A good head padded past the limit with an unknown key is refused by its length alone.
    assert_eq!(payload[0], 0xa2, "a map of two keys");
    let mut long = payload.clone();
    long[0] = 0xa3;
    long.extend([0x18, 0x63, 0x59, 0x0b, 0x00]);
    long.resize(long.len() + 2816, 0);
    assert!(Head::receive(&long).is_ok(), "only its length is wrong");
    assert!(long.len() > 2700);
    assert_eq!(phone.shown(&long).await, PushShown::Fixed);
    for len in (0..payload.len()).step_by(37) {
        assert_eq!(
            phone.shown(&payload[..len]).await,
            PushShown::Fixed,
            "{len}"
        );
    }
    for at in (0..payload.len()).step_by(23) {
        let mut flipped = payload.clone();
        flipped[at] ^= 1;
        assert_eq!(phone.shown(&flipped).await, PushShown::Fixed, "bit at {at}");
    }
    assert_eq!(phone.shown(&payload).await, notice("Desk", true, false));
}

#[tokio::test]
async fn a_state_that_lacks_something_shows_the_fixed_text() {
    let lacks: [fn(&mut State); 3] = [
        |s| s.relay = None,
        |s| s.devices.clear(),
        |s| s.prekeys.clear(),
    ];
    for lack in lacks {
        let phone = Phone::new();
        let payload = from_desk(&phone, 2);
        phone.change(lack);
        assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
    }
    let empty = TempDir::new().unwrap();
    let shown = push_shown(empty.path().join("none"), vault(empty.path()), vec![1]).await;
    assert_eq!(shown, PushShown::Fixed);
    assert_eq!(fs::read_dir(empty.path()).unwrap().count(), 0);
}

/// Every file of `dir` and its content.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut all = BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            all.extend(files(&path));
        } else if path.file_name().is_some_and(|name| name != "lock") {
            // The home's lock holds no data, and Windows refuses to read it while it is taken.
            all.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    all
}

#[tokio::test]
async fn on_push_works_while_the_home_is_locked_and_writes_nothing() {
    let phone = Phone::new();
    let core = Core::open(options(&phone.home()).0).unwrap();
    let (payload, before) = (from_desk(&phone, 2), files(&phone.home()));
    assert_eq!(phone.shown(&payload).await, notice("Desk", true, false));
    assert_eq!(core.on_push(&payload).await, notice("Desk", true, false));
    assert_eq!(files(&phone.home()), before);
    // A plain old state is not migrated here.
    drop(core);
    let plain = serde_json::to_vec(&phone.state()).unwrap();
    fs::remove_file(phone.home().join("state.sealed")).unwrap();
    fs::write(phone.home().join("state.json"), plain).unwrap();
    let before = files(&phone.home());
    assert_eq!(phone.shown(&payload).await, PushShown::Fixed);
    assert_eq!(files(&phone.home()), before);
}

/// A vault that takes `0` to answer, then fails or panics.
struct Bad(Duration, bool);

impl KeyVault for Bad {
    fn master_key(&self) -> Result<[u8; 32], Error> {
        std::thread::sleep(self.0);
        assert!(!self.1, "a vault that panics");
        Err(Error::Usage("locked".into()))
    }
}

#[tokio::test]
async fn a_vault_that_blocks_or_panics_shows_the_fixed_text_in_time() {
    let phone = Phone::new();
    let payload = from_desk(&phone, 2);
    for bad in [
        Bad(Duration::from_secs(5), false),
        Bad(Duration::ZERO, true),
    ] {
        let started = Instant::now();
        let shown = push_shown(phone.home(), Arc::new(bad), payload.clone()).await;
        assert_eq!(shown, PushShown::Fixed);
        assert!(started.elapsed() < Duration::from_millis(2500));
    }
}

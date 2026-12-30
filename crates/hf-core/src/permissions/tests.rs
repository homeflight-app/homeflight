use std::path::Path;

use hf_proto::common::{Ext, Signed};
use hf_proto::control::{Control, ErrorMsg, ResendRequest, WakeNotice};
use hf_proto::envelope::manifest::{KIND_CONTROL, KIND_FILES, KIND_NOTE};

use super::{Places, Verdict, allow, dir_name, follow_labels, type_of};
use crate::api::Folder;
use crate::state::{Device, Grant, PairKind, State};

fn person(accepted: bool, folder: Option<[u8; 16]>) -> Device {
    Device {
        kind: PairKind::Person,
        accepted,
        grant: Some(Grant { folder }),
        ..Device::default()
    }
}

#[test]
fn every_control_type_of_a_person_is_listed_or_dropped() {
    let places = Places {
        inbox: Path::new("/in"),
        own: Path::new("/in/ana"),
        folders: &[],
    };
    for accepted in [false, true] {
        for ty in 0..=40 {
            let verdict = allow(
                &person(accepted, None),
                KIND_CONTROL,
                None,
                Some(ty),
                &places,
            );
            let may = matches!(ty, 1..=7 | 10 | 16 | 19 | 21) || (accepted && matches!(ty, 8 | 13));
            assert_eq!(
                verdict != Verdict::Drop,
                may,
                "type {ty}, accepted {accepted}"
            );
        }
    }
}

#[test]
fn a_person_lands_only_where_granted() {
    let tmp = tempfile::TempDir::new().unwrap();
    let folders = [
        Folder {
            id: hex::encode([1; 16]),
            label: "given".into(),
            path: tmp.path().to_owned(),
        },
        Folder {
            id: hex::encode([2; 16]),
            label: "other".into(),
            path: tmp.path().join(".."),
        },
        Folder {
            id: hex::encode([3; 16]),
            label: "away".into(),
            path: tmp.path().join("away"),
        },
    ];
    let places = Places {
        inbox: Path::new("/in"),
        own: Path::new("/in/ana"),
        folders: &folders,
    };
    let files = |device: &Device, asks| allow(device, KIND_FILES, asks, None, &places);
    let asked = [None, Some([1; 16]), Some([2; 16]), Some([9; 16])];
    for asks in asked {
        let to_inbox = files(&person(true, None), asks);
        assert_eq!(to_inbox, Verdict::Accept(Path::new("/in/ana")));
        let to_folder = files(&person(true, Some([1; 16])), asks);
        assert_eq!(to_folder, Verdict::Accept(tmp.path()));
        // One the user took away grants nothing, and the sender is told.
        assert_eq!(files(&person(true, Some([9; 16])), asks), Verdict::Refuse);
        assert_eq!(files(&person(false, Some([9; 16])), asks), Verdict::Refuse);
        // One whose directory is not there gives way to the person's own, as the inbox does.
        let away = files(&person(true, Some([3; 16])), asks);
        assert_eq!(away, Verdict::Accept(Path::new("/in/ana")));
        assert_eq!(files(&person(false, None), asks), Verdict::AskFirst);
    }
    let note = allow(&person(false, None), KIND_NOTE, None, None, &places);
    assert_eq!(note, Verdict::AskFirst);
    for kind in [0, KIND_CONTROL, 4, 99] {
        let verdict = allow(&person(true, None), kind, None, None, &places);
        assert_eq!(verdict, Verdict::Drop, "kind {kind}");
    }
}

#[test]
fn a_name_never_makes_a_path() {
    for name in ["", "..", "../x", "a/b", "a\\b", "\u{202e}"] {
        assert_eq!(
            dir_name(name, "0123456789", &[]),
            "person-01234567",
            "{name:?}"
        );
    }
    assert_eq!(dir_name(".hf-partial", "0123456789", &[]), "_.hf-partial");
    assert_eq!(dir_name("Ana", "0123456789", &["ana"]), "01234567 Ana");
}

fn called(identity: &str, name: &str, label: &str) -> Device {
    Device {
        identity: identity.repeat(32),
        name: name.into(),
        label: label.into(),
        inbox_dir: name.into(),
        ..person(true, None)
    }
}

fn follow(devices: Vec<Device>) -> State {
    let mut state = State {
        devices,
        ..State::default()
    };
    follow_labels(&mut state);
    assert!(!follow_labels(&mut state), "it goes on changing");
    state
}

#[test]
fn a_persons_directory_has_the_name_the_user_gave() {
    let named = "M\u{f3}vil de Ana";
    let mut state = follow(vec![called("0a", "trial-b", named), called("0b", "b", "")]);
    assert_eq!(state.devices[0].inbox_dir, named);
    assert_eq!(state.devices[0].old_inbox_dirs, ["trial-b"]);
    // Without one of the user's, the one there was.
    assert_eq!(state.devices[1].inbox_dir, "b");
    assert!(state.devices[1].old_inbox_dirs.is_empty());

    // Called as before, theirs is the one of before.
    state.devices[0].label = "trial-b".into();
    let state = follow(state.devices);
    assert_eq!(state.devices[0].inbox_dir, "trial-b");
    assert_eq!(state.devices[0].old_inbox_dirs, [named]);
}

/// 0.1.0 kept runs of spaces and U+034F in the names of directories.
#[test]
fn a_directory_that_an_older_version_made_goes_on() {
    let old = "Ana  L\u{34f}pez";
    let state = follow(vec![called("0a", old, old), called("0b", old, "")]);
    for device in &state.devices {
        assert_eq!(super::inbox_dir(device), old);
        assert!(device.old_inbox_dirs.is_empty());
    }
}

#[test]
fn a_name_the_user_gave_is_cleaned_and_never_takes_the_directory_of_another() {
    let state = follow(vec![
        called("0a", "a", "Ana"),
        called("0b", "b", "ana"),
        // Where files of the first are.
        called("0c", "c", "A"),
        called("0d", "d", "../x"),
        called("0e", "e", "CON"),
    ]);
    let dirs: Vec<_> = state.devices.iter().map(|d| d.inbox_dir.as_str()).collect();
    let cleaned = dir_name("CON", "", &[]);
    assert_ne!(cleaned, "CON");
    let theirs = [
        "Ana",
        "0b0b0b0b ana",
        "0c0c0c0c A",
        "person-0d0d0d0d",
        &cleaned,
    ];
    assert_eq!(dirs, theirs);
}

/// The controls no answer is made of still pass through the table: what a person may say of them.
#[test]
fn a_persons_resend_wake_notice_and_error_controls_obey_the_table() {
    let places = Places {
        inbox: Path::new("/in"),
        own: Path::new("/in/ana"),
        folders: &[],
    };
    let may = |accepted, control: &Control| {
        let ty = Some(type_of(control));
        let person = person(accepted, None);
        allow(&person, KIND_CONTROL, None, ty, &places) != Verdict::Drop
    };
    let resend = Control::ResendRequest(Box::new(ResendRequest {
        transfer: [1; 16],
        prekey: Signed::default(),
        resend: 1,
        ext: Ext::default(),
    }));
    let notice = Control::WakeNotice(WakeNotice::default());
    let error = Control::Error(ErrorMsg {
        transfer: [1; 16],
        code: hf_proto::Error::Rejected,
        ext: Ext::default(),
    });
    for accepted in [false, true] {
        assert!(may(accepted, &resend) && may(accepted, &error));
        assert_eq!(may(accepted, &notice), accepted);
    }
}

#[test]
fn a_person_who_removed_this_device_may_only_answer() {
    let places = Places {
        inbox: Path::new("/in"),
        own: Path::new("/in/ana"),
        folders: &[],
    };
    for accepted in [false, true] {
        let ended = Device {
            ended_by_peer: true,
            ..person(accepted, None)
        };
        for kind in [KIND_FILES, KIND_NOTE] {
            assert_eq!(allow(&ended, kind, None, None, &places), Verdict::Drop);
        }
        for ty in 0..=40 {
            let verdict = allow(&ended, KIND_CONTROL, None, Some(ty), &places);
            let may = matches!(ty, 1..=6 | 10 | 16);
            assert_eq!(verdict != Verdict::Drop, may, "type {ty}");
        }
        // They paired again: the new pair is about to take the place of this one.
        let again = Device {
            next: Some(Box::new(person(accepted, None))),
            ..ended
        };
        let verdict = allow(&again, KIND_FILES, None, None, &places);
        assert_ne!(verdict, Verdict::Drop);
    }
}

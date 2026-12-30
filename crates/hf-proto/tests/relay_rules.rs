//! Relay API rules the vectors do not cover: non-canonical header values and paths, reserved live types,
//! `crit` and the metrics text.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

use hf_proto::Error;
use hf_proto::relay::{
    BytePath, LiveToClient, LiveToRelay, OwnerAuth, QuotaStatusHeader, QuotaTier, Route,
    is_unknown_live_frame, metrics, parse_hash_header,
};

const M: &str = "e0ad68ba088bcce107f8f8ed4f221636";
const KEY: &str = "-u9YyUlctuI0LzDo104KP2b54vTSIIBMu0s0JEDUfsg";
const SIG: &str =
    "LVnrx9r-_3B7ooSrspY3uVMhQKn5poI8Tuxp8VqEIcikUZyPFV6LdfMAzpd_je5y2EMhcPHT80n5F6jb_YZYCw";

#[test]
fn routes_have_one_form() {
    let bad = [
        format!("/v1/pipe/{}/{M}/1", M.to_uppercase()),
        format!("/v1/pipe/{M}/{M}/01"),
        format!("/v1/pipe/{M}/{M}/"),
        // §6.1: a transfer has at most 16384 chunks.
        format!("/v1/pipe/{M}/{M}/16385"),
        format!("/v1/mailbox/{M}/{M}/16385"),
        format!("/v1/mailbox/{M}/{M}/{}", u64::MAX),
        format!("/v1/watch/{M}?x=1"),
        format!("/v1/card/{M}"),
        format!("/v1/card/{M}?for=00"),
        format!("/v1/presence/{M}/"),
        "/v1/pair/12".into(),
        "/v1/pair/1234".into(),
        "/v2/capabilities".into(),
        format!("/v1/mailbox/{M}/{}", "a".repeat(300)),
    ];
    for target in bad {
        assert_eq!(Route::parse(&target), Err(Error::BadRequest), "{target}");
    }
    for n in [0, 1, 16384] {
        let ok = format!("/v1/mailbox/{M}/{M}/{n}");
        assert_eq!(Route::parse(&ok).unwrap().target(), ok);
    }
}

#[test]
fn only_a_well_formed_live_frame_of_another_type_is_unknown() {
    let unknown: [&[u8]; 6] = [
        &[0x82, 0x08, 0xa0],
        &[0x82, 0x09, 0xa0],
        &[0x82, 0x0a, 0xa1, 0x01, 0x02],
        &[0x82, 0x0d, 0xa0],
        &[0x82, 0x18, 0x18, 0x83, 0x01, 0x02, 0x03],
        &[0x82, 0x19, 0x01, 0x00, 0xf6],
    ];
    for frame in unknown {
        assert!(is_unknown_live_frame(frame), "{frame:x?}");
        assert!(LiveToClient::decode(frame).is_err());
        assert!(LiveToRelay::decode(frame).is_err());
    }
    let bad: [&[u8]; 14] = [
        &[],
        &[0x82],
        &[0x0d],
        // Known types, whose body does not decode or that go the other way.
        &[0x82, 0x01, 0xa0],
        &[0x82, 0x04, 0x01],
        &[0x82, 0x07, 0xa0],
        &[0x82, 0x0c, 0xa0],
        // An unknown one cut short, with something behind, or with a third item.
        &[0x82, 0x0d],
        &[0x82, 0x0d, 0xa0, 0x00],
        &[0x83, 0x0d, 0xa0, 0xa0],
        // Its type or its body in an encoding that §2.1 refuses.
        &[0x82, 0x18, 0x0d, 0xa0],
        &[0x82, 0x0d, 0xa2, 0x02, 0x00, 0x01, 0x00],
        &[0x82, 0x0d, 0xbf, 0xff],
        &[0x9f, 0x0d, 0xa0, 0xff],
    ];
    for frame in bad {
        assert!(!is_unknown_live_frame(frame), "{frame:x?}");
    }
    let long = [
        &[0x82, 0x0d, 0x5a, 0x00, 0x01, 0x00, 0x00][..],
        &vec![0; 65536],
    ]
    .concat();
    assert!(!is_unknown_live_frame(&long), "over 64 KiB");
}

#[test]
fn headers_have_one_form() {
    assert!(OwnerAuth::parse(KEY, "1797120000", SIG).is_ok());
    for (k, t, s) in [
        (KEY, "01797120000", SIG),
        (KEY, "+1797120000", SIG),
        (KEY, "1099511627776", SIG),
        (&format!("{KEY}="), "1", SIG),
        (KEY, "1", &SIG[1..]),
    ] {
        assert_eq!(
            OwnerAuth::parse(k, t, s),
            Err(Error::BadRequest),
            "{k} {t} {s}"
        );
    }
    assert!(parse_hash_header(&KEY[..42]).is_err());
    for v in [
        "3,1,1",
        "1,1",
        "1,1,1,1",
        "1,01,1",
        "1,1,1099511627776",
        "1, 1,1",
    ] {
        assert_eq!(QuotaStatusHeader::parse(v), Err(Error::BadRequest), "{v}");
    }
}

#[test]
fn live_frames() {
    // Types 8 and 13 are reserved; a type of the other direction is refused.
    assert_eq!(
        LiveToClient::decode(&[0x82, 0x08, 0xa0]),
        Err(Error::BadRequest)
    );
    assert_eq!(
        LiveToRelay::decode(&[0x82, 0x0d, 0xa0]),
        Err(Error::BadRequest)
    );
    assert_eq!(
        LiveToRelay::decode(&[0x82, 0x01, 0xa0]),
        Err(Error::BadRequest)
    );
    // Types 9 and 10 are reserved too: unknown to the decoders.
    assert_eq!(
        LiveToRelay::decode(&[0x82, 0x09, 0xa0]),
        Err(Error::BadRequest)
    );
    assert_eq!(
        LiveToClient::decode(&[0x82, 0x0a, 0xa0]),
        Err(Error::BadRequest)
    );
    // hello {0: [9]}: an unknown critical key.
    let hello = [0x82, 0x02, 0xa1, 0x00, 0x81, 0x09];
    assert_eq!(LiveToRelay::decode(&hello), Err(Error::CriticalUnknown));
}

#[test]
fn unknown_error_code_is_kept() {
    let bytes = [0x82, 0x0c, 0xa1, 0x01, 0x17]; // live error: relay-error {1: 23}
    let frame = LiveToClient::decode(&bytes).unwrap();
    let LiveToClient::Error(e) = &frame else {
        panic!("not an error")
    };
    assert_eq!(e.code, Error::Unknown(23));
    assert_eq!(frame.encode(), bytes);
}

#[test]
fn metrics_text() {
    let text = metrics(&[(BytePath::IrohRelay, 5)], &[(QuotaTier::Free, 2)]);
    assert_eq!(
        text,
        "# TYPE hf_relay_bytes_total counter\nhf_relay_bytes_total{path=\"iroh_relay\"} 5\n\
         # TYPE hf_relay_quota_exhausted_total counter\nhf_relay_quota_exhausted_total{tier=\"free\"} 2\n"
    );
}

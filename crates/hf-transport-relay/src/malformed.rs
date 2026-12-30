//! Fuzz-style tests: mutated frames and answers must come out as errors, never as panics.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use hf_proto::Error;
use hf_proto::relay::{
    LiveChallenge, LiveToClient, LiveWelcome, PipeOffer, QuotaStatus, QuotaTier, RelayError,
    RelayQuery,
};
use reqwest::header::{HeaderMap, HeaderValue};

use crate::http::map_error;
use crate::live::event_of;

fn frames() -> Vec<Vec<u8>> {
    let status = QuotaStatus {
        tier: QuotaTier::Free,
        used: 5,
        limit: 100,
        resets: 1_800_000_000,
        ..QuotaStatus::default()
    };
    [
        LiveToClient::Challenge(LiveChallenge {
            registration: vec![1; 16],
            ..LiveChallenge::default()
        }),
        LiveToClient::Welcome(Box::new(LiveWelcome {
            quota: status.clone(),
            ..LiveWelcome::default()
        })),
        LiveToClient::PipeOffer(PipeOffer {
            n: 3,
            length: 10,
            ..PipeOffer::default()
        }),
        LiveToClient::Query(RelayQuery::default()),
        LiveToClient::QuotaStatus(status),
        LiveToClient::Error(RelayError {
            code: Error::RateLimited,
            retry_after: Some(3),
            time: None,
            ext: hf_proto::common::Ext::default(),
        }),
    ]
    .iter()
    .map(LiveToClient::encode)
    .collect()
}

/// Every position set to a few values, every truncation, and some garbage.
fn mutations(valid: &[u8]) -> Vec<Vec<u8>> {
    let mut out = vec![Vec::new(), vec![0xff; 40], vec![0x82, 0x0c], vec![0x9f; 64]];
    for cut in 0..valid.len() {
        out.push(valid[..cut].to_vec());
    }
    for i in 0..valid.len() {
        for v in [
            0x00,
            0x1f,
            0x7f,
            0x80,
            0xa0,
            0xbf,
            0xff,
            valid[i].wrapping_add(1),
        ] {
            let mut m = valid.to_vec();
            m[i] = v;
            out.push(m);
        }
    }
    let mut long = valid.to_vec();
    long.extend_from_slice(&[0; 9]);
    out.push(long);
    out
}

#[test]
fn mutated_frames_never_panic_and_valid_ones_decode() {
    let mut decoded = 0;
    for valid in frames() {
        assert!(LiveToClient::decode(&valid).is_ok());
        for m in mutations(&valid) {
            if let Ok(frame) = LiveToClient::decode(&m) {
                decoded += 1;
                _ = event_of(frame);
            }
        }
    }
    assert!(decoded > 0);
}

#[test]
fn a_challenge_or_welcome_after_the_welcome_is_a_protocol_error() {
    for valid in frames().iter().take(2) {
        let frame = LiveToClient::decode(valid).unwrap();
        assert!(event_of(frame).is_err());
    }
}

#[test]
fn error_answers_map_to_codes_whatever_the_body() {
    let body = RelayError {
        code: Error::QuotaExceeded,
        retry_after: Some(60),
        time: Some(1_800_000_000),
        ext: hf_proto::common::Ext::default(),
    }
    .encode();
    let mut headers = HeaderMap::new();
    headers.insert(
        "hf-quota-status",
        HeaderValue::from_static("1,0,1800000000"),
    );
    let (e, time) = map_error(429, &headers, &body);
    assert_eq!(e.code(), Some(Error::QuotaExceeded));
    assert_eq!(time, Some(1_800_000_000));
    for m in mutations(&body) {
        _ = map_error(429, &headers, &m);
    }
    for value in [
        "", "1", "1,2", "9,9,9", "1,2,3,4", "01,2,3", "x", "1,-2,3", "\u{7f}",
    ] {
        let mut h = HeaderMap::new();
        if let Ok(v) = HeaderValue::from_str(value) {
            h.insert("hf-quota-status", v);
        }
        _ = map_error(500, &h, b"");
    }
    assert_eq!(
        map_error(404, &HeaderMap::new(), b"").0.code(),
        Some(Error::NotFound)
    );
    assert_eq!(map_error(502, &HeaderMap::new(), b"<html>").0.code(), None);
}

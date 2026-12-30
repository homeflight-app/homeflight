//! Proof of work (wire.md §8.5): the vectors, solving and verifying, and the client caps.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, missing_docs)]

mod support;

use hf_crypto::{Error, pow};
use hf_proto::common::Ext;
use hf_proto::relay::{PowParams, PowSolution};
use support::{arr, cbor, find, unhex};

/// A solve that runs to the end.
fn solve(params: &PowParams, mailbox: &[u8; 32], challenge: &[u8]) -> Result<PowSolution, Error> {
    pow::solve(params, mailbox, challenge, |_| true).map(Option::unwrap)
}

/// A relay check whose challenge MAC and age pass.
fn verify(params: &PowParams, mailbox: &[u8; 32], solution: &PowSolution) -> Result<(), Error> {
    pow::verify(params, mailbox, solution, |_| true)
}

fn defaults() -> (PowParams, [u8; 32], Vec<u8>) {
    let v = find("pow", "pow-default");
    let i = &v["inputs"];
    assert_eq!(i["memory_kib"], 4096);
    assert_eq!(i["iterations"], 1);
    assert_eq!(i["lanes"], 1);
    assert_eq!(i["bits"], 7);
    (
        PowParams::default(),
        arr(&i["mailbox_pk"]),
        unhex(&i["challenge"]),
    )
}

#[test]
fn solves_the_vector() {
    let (params, mailbox, challenge) = defaults();
    let v = find("pow", "pow-default");
    let solution = solve(&params, &mailbox, &challenge).unwrap();
    assert_eq!(solution, PowSolution::decode(&cbor(&v)).unwrap());
    assert_eq!(solution.nonce.to_vec(), unhex(&v["outputs"]["nonce"]));
    let out = pow::argon2_output(&params, &mailbox, &solution.nonce, &challenge).unwrap();
    assert_eq!(out.to_vec(), unhex(&v["outputs"]["argon2id_output"]));
    assert_eq!(verify(&params, &mailbox, &solution), Ok(()));
}

#[test]
fn rejects_too_few_bits() {
    let (params, mailbox, challenge) = defaults();
    let v = find("pow", "pow-too-few-bits");
    let solution = PowSolution::decode(&cbor(&v)).unwrap();
    let out = pow::argon2_output(&params, &mailbox, &solution.nonce, &challenge).unwrap();
    assert_eq!(out.to_vec(), unhex(&v["inputs"]["argon2id_output"]));
    assert_eq!(verify(&params, &mailbox, &solution), Err(Error::PowInvalid));
}

#[test]
fn associated_data_is_mixed_in() {
    // Without the associated data the found nonce gives another output (§8.5 rule 2); ours is the one with.
    let (params, mailbox, challenge) = defaults();
    let v = find("pow", "pow-no-associated-data");
    let nonce = arr(&v["inputs"]["nonce"]);
    let without = "322bd1a0c4ca086c4fff997921e071da103ed42459e3e370cc9531d39fc97cd6";
    let out = pow::argon2_output(&params, &mailbox, &nonce, &challenge).unwrap();
    assert_ne!(hex::encode(out), without);
    assert!(v["error"].as_str().unwrap().contains(without));
}

#[test]
fn wrong_mailbox_or_challenge_fails() {
    let (params, mailbox, challenge) = defaults();
    let solution = solve(&params, &mailbox, &challenge).unwrap();
    // The vector's nonce is the first one: with 7 bits, other inputs almost surely fail at it.
    assert_eq!(verify(&params, &[0; 32], &solution), Err(Error::PowInvalid));
    let other = PowSolution {
        challenge: vec![1; 32],
        ..solution
    };
    assert_eq!(verify(&params, &mailbox, &other), Err(Error::PowInvalid));
}

fn params(memory_kib: u64, iterations: u64, bits: u64) -> PowParams {
    PowParams {
        memory_kib,
        iterations,
        bits,
        ext: Ext::default(),
    }
}

#[test]
fn caps() {
    // At the caps the parameters are accepted; one past any of them is refused before any work.
    assert!(pow::within_caps(&params(65536, 3, 12)));
    assert!(pow::within_caps(&params(8, 1, 0)));
    let (_, mailbox, challenge) = defaults();
    for above in [params(65537, 1, 0), params(8, 4, 0), params(8, 1, 13)] {
        assert!(!pow::within_caps(&above));
        assert_eq!(solve(&above, &mailbox, &challenge), Err(Error::TooLarge));
        let solution = PowSolution {
            challenge: challenge.clone(),
            nonce: [0; 16],
            ext: Ext::default(),
        };
        assert_eq!(verify(&above, &mailbox, &solution), Err(Error::TooLarge));
    }
    assert_eq!(
        solve(&params(4, 1, 0), &mailbox, &challenge),
        Err(Error::TooLarge)
    );
}

#[test]
fn zero_bits_take_the_first_nonce() {
    let (_, mailbox, challenge) = defaults();
    let cheap = params(8, 1, 0);
    let solution = solve(&cheap, &mailbox, &challenge).unwrap();
    assert_eq!(solution.nonce, [0; 16]);
    assert_eq!(solution.challenge, challenge);
}

#[test]
fn solve_stops_when_asked() {
    // The vector's first nonce has too few bits at 12, so the search would go on; the caller stops it
    // after three runs and is asked before each one.
    let (_, mailbox, challenge) = defaults();
    let mut asked = Vec::new();
    let stopped = pow::solve(&params(8, 1, 12), &mailbox, &challenge, |done| {
        asked.push(done);
        done < 3
    });
    assert_eq!(stopped, Ok(None));
    assert_eq!(asked, [0, 1, 2, 3]);
    assert_eq!(
        pow::solve(&params(8, 1, 0), &mailbox, &challenge, |_| false),
        Ok(None)
    );
}

#[test]
fn verify_checks_the_challenge_first() {
    let (params, mailbox, challenge) = defaults();
    let solution = solve(&params, &mailbox, &challenge).unwrap();
    let mut seen = Vec::new();
    let refused = pow::verify(&params, &mailbox, &solution, |c| {
        seen.extend_from_slice(c);
        false
    });
    assert_eq!(refused, Err(Error::PowInvalid));
    assert_eq!(seen, challenge);
}

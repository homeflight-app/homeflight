//! Generates the wire format test vectors in `spec/vectors/` (wire.md).
//!
//! Every key, nonce and time is fixed, so two runs give identical files. age encryption
//! always draws fresh randomness, so each age object is kept in `spec/vectors/age/` and
//! reused as long as it still decrypts to the expected plaintext; vectors that contain
//! age objects are therefore decryption vectors of a fixed ciphertext.

mod agekeys;
mod cbor;
mod ctors;
mod family;
mod must;
mod powutil;
mod prelude;
mod prims;

use prelude::*;

fn main() {
    let out = std::env::args().nth(1).map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../spec/vectors"),
        PathBuf::from,
    );
    fs::create_dir_all(&out).must();
    let g = Gen {
        out,
        seen: std::cell::RefCell::default(),
    };
    let init = family::init::build();
    family::common::run(&g, &init);
    family::padme::run(&g);
    let transfer = family::transfer::run(&g, &init);
    family::envelope::run(&g, &init, &transfer);
    let manifest = family::manifest::run(&g, &init, &transfer);
    family::chunks::run(&g, &init, &transfer);
    let resend = family::resend::run(&g, &init, &transfer);
    let relaystruct = family::relaystruct::run(&init, &resend, &transfer);
    family::signatures::run(&g, &init, &relaystruct, &resend, &transfer);
    family::age::run(&g, &init);
    let wake = family::wake::run(&g, &init, &relaystruct);
    let relayapi = family::relayapi::run(&init, &manifest, &relaystruct, &transfer);
    family::relayapi2::run(&g, &init, &manifest, &relayapi, &transfer, &wake);
    family::contacts::run(&g, &init, &relaystruct, &wake);
    family::control::run(&g);
    family::pairing::run(&g, &init, &relaystruct);
    family::pow::run(&g, &init, &relayapi, &relaystruct);
    family::limits::run(&g, &init, &relaystruct, &resend, &wake);
    family::notes::run(&g, &init);
}

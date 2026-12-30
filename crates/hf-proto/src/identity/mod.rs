//! Identities (wire.md §3): prekeys, device cards, and the control maps that carry relations to own
//! devices and contacts (§3.5, §7.2 types 15 and 21).
//!
//! Byte layouts and structural limits only. Signatures and hashes stay as bytes (`hf-crypto`), and the
//! state of a relation is decided by `hf-identity`.

pub mod card;
pub mod contact_view;
pub mod prekey;

use crate::Error;
use crate::cbor::{Reader, write_array_head};
use crate::common::Message;

/// Key 1 of a control map: fails unless it is `ty`.
fn read_type(r: &mut Reader<'_>, ty: u64) -> Result<(), Error> {
    if r.uint()? == ty {
        Ok(())
    } else {
        Err(Error::BadRequest)
    }
}

fn write_items<T: Message>(out: &mut Vec<u8>, items: &[T]) {
    write_array_head(out, items.len());
    for i in items {
        i.write(out);
    }
}

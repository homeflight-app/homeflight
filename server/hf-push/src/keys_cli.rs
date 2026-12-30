//! `hf-push keys ...`: the wake-token box keys and the signed key list (wire.md §11.1), made off the
//! server (`server/deploy/KEYS.md`).

use std::fs::OpenOptions;
use std::io::Write;
use std::time::{SystemTime, UNIX_EPOCH};

use bech32::primitives::decode::CheckedHrpstring;
use bech32::{Bech32, Hrp};
use hf_crypto::keys::{PushSigningKey, Signer};
use hf_crypto::push::PushSecret;
use hf_proto::common::Ext;
use hf_proto::limits::PUSH_KEY_MAX_LIFE;
use hf_proto::push::{PushKey, PushKeys};

const USAGE: &str = "usage: hf-push keys new-box --out <FILE> | new-signer --out <FILE> | \
sign --signer <FILE> --key <PUBLIC HEX> [--key <PUBLIC HEX>] --valid-days <N>";
const DAY: u64 = 24 * 3600;

/// Runs `hf-push keys <args>`.
///
/// # Errors
/// A message for the user: bad arguments or a file or key that cannot be read or written.
pub fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("new-box") => new_box(&args[1..]),
        Some("new-signer") => new_signer(&args[1..]),
        Some("sign") => sign(&args[1..]),
        _ => Err(USAGE.into()),
    }
}

/// A new sealed-box secret in `--out`, and its public key in hex on stdout.
fn new_box(args: &[String]) -> Result<(), String> {
    let path = out_path(args)?;
    let secret = PushSecret::generate(1);
    let text = secret.to_secret();
    write_private(&path, &text)?;
    let public = recipient_bytes(&secret.recipient())?;
    println!("{}", hex::encode(public));
    Ok(())
}

/// A new Ed25519 seed for the push-key signing key in `--out` (0600), and its public key in hex on stdout.
fn new_signer(args: &[String]) -> Result<(), String> {
    let path = out_path(args)?;
    let key = PushSigningKey::generate().map_err(|_| "cannot generate a signing key")?;
    let seed = key.to_seed();
    write_private(&path, &hex::encode(*seed))?;
    println!("{}", hex::encode(key.public()));
    Ok(())
}

/// The hex of the encoded `signed-push-keys` for one or two box public keys, on stdout.
fn sign(args: &[String]) -> Result<(), String> {
    let (signer_path, public_keys, days) = parse_sign_args(args)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "the clock is set before 1970")?
        .as_secs();
    let not_after = now + days * DAY;
    let mut keys = Vec::new();
    for (index, public_hex) in public_keys.iter().enumerate() {
        let key_id = u64::try_from(index + 1).map_err(|_| "too many keys")?;
        keys.push(PushKey {
            key_id,
            recipient: recipient_from_hex(public_hex)?,
            not_after,
            ext: Ext::default(),
        });
    }
    let signing = PushSigningKey::from_seed(&read_signer(&signer_path)?);
    let signed = signing.sign(PushKeys {
        keys,
        issued: now,
        ext: Ext::default(),
    });
    println!("{}", hex::encode(signed.encode()));
    Ok(())
}

/// The `--out` path of `new-box` and `new-signer`.
fn out_path(args: &[String]) -> Result<String, String> {
    match args {
        [flag, path] if flag == "--out" => Ok(path.clone()),
        _ => Err(USAGE.into()),
    }
}

/// `--signer`, one or two `--key` and `--valid-days`, in any order.
fn parse_sign_args(args: &[String]) -> Result<(String, Vec<String>, u64), String> {
    let (mut signer, mut keys, mut days) = (None, Vec::new(), None);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let value = it.next().ok_or(USAGE)?;
        match flag.as_str() {
            "--signer" => signer = Some(value.clone()),
            "--key" => keys.push(value.clone()),
            "--valid-days" => days = Some(value.parse::<u64>().map_err(|_| USAGE.to_owned())?),
            _ => return Err(USAGE.into()),
        }
    }
    let max_days = PUSH_KEY_MAX_LIFE / DAY;
    if keys.is_empty() || keys.len() > 2 {
        return Err("sign needs one or two --key".into());
    }
    let days = days.ok_or(USAGE)?;
    if days == 0 || days > max_days {
        return Err(format!("--valid-days must be between 1 and {max_days}"));
    }
    Ok((signer.ok_or(USAGE)?, keys, days))
}

/// Writes `text` and a newline to a new file only the owner can read.
fn write_private(path: &str, text: &str) -> Result<(), String> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    // The server runs on Unix; elsewhere the folder's own permissions are all there is.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(path)
        .map_err(|_| format!("cannot create {path}"))?;
    writeln!(file, "{text}").map_err(|_| format!("cannot write {path}"))
}

/// The 32-byte seed in the signer's file.
fn read_signer(path: &str) -> Result<[u8; 32], String> {
    let text = std::fs::read_to_string(path).map_err(|_| format!("cannot read {path}"))?;
    hex::decode(text.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| "the signer file does not hold 64 hex digits".into())
}

/// The `age1...` recipient of a 32-byte X25519 public key in hex.
fn recipient_from_hex(public_hex: &str) -> Result<String, String> {
    let bytes: [u8; 32] = hex::decode(public_hex.trim())
        .ok()
        .and_then(|b| b.try_into().ok())
        .ok_or("--key must be 64 hex digits")?;
    let hrp = Hrp::parse("age").map_err(|_| "cannot encode the key")?;
    bech32::encode_lower::<Bech32>(hrp, &bytes).map_err(|_| "cannot encode the key".into())
}

/// The 32 public-key bytes of an `age1...` recipient.
fn recipient_bytes(recipient: &str) -> Result<[u8; 32], String> {
    let parsed = CheckedHrpstring::new::<Bech32>(recipient).map_err(|_| "not an age recipient")?;
    let age = Hrp::parse("age").map_err(|_| "not an age recipient")?;
    if parsed.hrp() != age {
        return Err("not an age recipient".into());
    }
    parsed
        .validate_segwit_padding()
        .map_err(|_| "not an age recipient")?;
    let bytes: Vec<u8> = parsed.byte_iter().collect();
    bytes
        .try_into()
        .map_err(|_| "not a 32-byte age recipient".into())
}

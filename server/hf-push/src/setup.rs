//! Reads the key and credential files named by the configuration.

use std::fs;

use hf_crypto::push::PushSecret;

use crate::apns::Apns;
use crate::auth::Auth;
use crate::config::Config;
use crate::fcm::Fcm;
use crate::provider::{Providers, client};

/// The keys and providers a configuration describes.
pub struct Built {
    /// Wake-token keys.
    pub secrets: Vec<PushSecret>,
    /// Providers.
    pub providers: Providers,
    /// The relay's shared secret; `None` only in development without `relay_secret_file`.
    pub auth: Option<Auth>,
    /// The public recipient of a key made at start (development only), to put in a key list.
    pub dev_recipient: Option<String>,
}

fn read(path: &str) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|_| format!("cannot read {path}"))
}

/// Production: keys, a provider and the shared secret must all be in the configuration.
fn check_production(config: &Config) -> Result<(), String> {
    if config.dev {
        return Ok(());
    }
    if config.keys.is_empty() {
        return Err("no [[keys]]; set dev = true only for development".into());
    }
    if config.relay_secret_file.is_none() {
        return Err("no relay_secret_file, the secret shared with hf-relay".into());
    }
    if config.apns.is_none() && config.fcm.is_none() {
        return Err("neither [apns] nor [fcm] is configured".into());
    }
    Ok(())
}

/// Reads every file.
///
/// # Errors
/// A message naming the file (never its content) that cannot be read or parsed.
pub fn build(config: &Config) -> Result<Built, String> {
    check_production(config)?;
    let mut secrets = Vec::new();
    for k in &config.keys {
        let text = String::from_utf8(read(&k.file)?).map_err(|_| "a key file is not text")?;
        secrets.push(
            PushSecret::from_secret(k.id, text.trim())
                .map_err(|_| "a key file is not an age key")?,
        );
    }
    let mut dev_recipient = None;
    if secrets.is_empty() {
        let secret = PushSecret::generate(1);
        dev_recipient = Some(secret.recipient());
        secrets.push(secret);
    }
    let mut auth = None;
    if let Some(path) = &config.relay_secret_file {
        let text = String::from_utf8(read(path)?).unwrap_or_default();
        auth = Auth::from_hex(&text, config.max_tracked);
        auth.as_ref()
            .ok_or("relay_secret_file must hold 64 hex digits")?;
    }
    let http = client(!config.dev)?;
    let apns = config
        .apns
        .as_ref()
        .map(|a| {
            Apns::new(
                http.clone(),
                &read(&a.key_file)?,
                (a.key_id.clone(), a.team_id.clone()),
                a.topics.clone(),
                (a.production_url.clone(), a.sandbox_url.clone()),
            )
        })
        .transpose()?;
    let fcm = config
        .fcm
        .as_ref()
        .map(|f| {
            Fcm::new(
                http.clone(),
                &read(&f.service_account_file)?,
                f.project.clone(),
                (f.api_url.clone(), f.token_url.clone()),
            )
        })
        .transpose()?;
    Ok(Built {
        secrets,
        providers: Providers { apns, fcm },
        auth,
        dev_recipient,
    })
}

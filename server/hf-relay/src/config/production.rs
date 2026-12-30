//! Production mode: what the relay refuses to start with unless `dev = true`.

use std::time::{SystemTime, UNIX_EPOCH};

use super::Config;

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Config {
    /// Production mode: every key comes from the configuration, the origin is the relay's own and
    /// `trusted_proxies` is set, whatever the listening address, unless `direct = true` says no proxy stands in
    /// front. Only `dev = true` relaxes this.
    pub(super) fn check_production(&self) -> Result<(), String> {
        if self.dev {
            return Ok(());
        }
        let Some(hex) = &self.push_keys_hex else {
            return Err(
                "push_keys_hex is not configured; set dev = true only for development".into(),
            );
        };
        crate::keys::check_push_keys(hex, now_secs())?;
        if self.push_url.is_some() && self.push_secret.is_none() {
            return Err("push_url needs push_secret_file, the secret shared with hf-push".into());
        }
        if self.origin == Config::default().origin {
            return Err("origin is the example origin; set the relay's own".into());
        }
        // Its faults are known and not cured: one address can fill the memory, and a restart loses what
        // offline devices left.
        if self.mailbox.enabled {
            return Err("the server mailbox is not ready for production; leave it off".into());
        }
        // Behind a proxy on any address, an empty list makes every client share the proxy's limits.
        if self.trusted_proxies.is_empty() && !self.direct {
            return Err(
                "trusted_proxies is empty; list the reverse proxy, or set direct = true when clients \
                        connect to the relay itself"
                    .into(),
            );
        }
        Ok(())
    }
}

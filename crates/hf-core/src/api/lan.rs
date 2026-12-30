//! The local search as a phone's app does it (`hf_transport_iroh::Told`): what it registers and what it found.

#[cfg(feature = "iroh")]
use hf_transport_iroh::Told;
#[cfg(feature = "iroh")]
use iroh::EndpointId;

use super::Core;
#[cfg(feature = "iroh")]
use super::Event;
#[cfg(feature = "iroh")]
use crate::net;
#[cfg(feature = "iroh")]
use crate::state::Store;

/// What the app registers in Bonjour so that the others find this device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanAnnouncement {
    /// The service type.
    pub service: String,
    /// The instance name: a plain label.
    pub instance: String,
    /// The port, the same for every address.
    pub port: u16,
    /// The TXT record, `key=value` each: Apple resolves no instance without one.
    pub txt: Vec<String>,
}

#[cfg(feature = "iroh")]
impl Core {
    /// What to register now; `None` while this device is not listening. [`Event::Device`] says when to ask
    /// again.
    #[must_use]
    pub fn lan_announcement(&self) -> Option<LanAnnouncement> {
        let links = self.inner.links.borrow().clone();
        let (instance, port) = links?.iroh()?.announcement()?;
        Some(LanAnnouncement {
            service: "_irohv1._udp".into(),
            instance,
            port,
            txt: vec!["v=1".into()],
        })
    }

    /// The app found `instance` at `addresses`, each `ip:port` or `[v6]:port`; none means it is gone.
    /// Anything that is not a paired device is ignored.
    pub fn lan_found(&self, instance: &str, addresses: &[String]) {
        let Ok(id) = instance.parse::<EndpointId>() else {
            return;
        };
        let Ok(state) = self.inner.store.load() else {
            return;
        };
        if net::allowed(&state).contains(&id) {
            Told::global().found(instance, addresses);
        }
    }

    /// Tells a shell that does the search to ask [`Core::lan_announcement`] again.
    pub(crate) fn lan_changed(&self) {
        if net::told() {
            self.inner.options.events.on_event(Event::Device);
        }
    }
}

/// Without the direct path (the iOS extensions) there is no local search: nothing to register or to keep.
#[cfg(not(feature = "iroh"))]
impl Core {
    /// Always `None`.
    #[must_use]
    #[allow(clippy::unused_self)]
    pub fn lan_announcement(&self) -> Option<LanAnnouncement> {
        None
    }

    /// Does nothing.
    #[allow(clippy::unused_self)]
    pub fn lan_found(&self, _instance: &str, _addresses: &[String]) {}

    #[allow(clippy::unused_self)]
    pub(crate) fn lan_changed(&self) {}
}

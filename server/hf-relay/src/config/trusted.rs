//! One entry of `trusted_proxies`: a reverse proxy's address or network.

use std::net::{IpAddr, Ipv6Addr};
use std::str::FromStr;

use serde::Deserialize;

/// A network as an IPv6 prefix; IPv4 ones are IPv4-mapped. A bare address is `/32` or `/128`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProxyNet {
    base: u128,
    prefix: u8,
}

fn v6_of(ip: IpAddr) -> Ipv6Addr {
    match ip {
        IpAddr::V4(a) => a.to_ipv6_mapped(),
        IpAddr::V6(a) => a,
    }
}

impl ProxyNet {
    /// Whether `ip` is inside the network.
    #[must_use]
    pub fn contains(self, ip: IpAddr) -> bool {
        let keep = u128::MAX
            .checked_shl(128 - u32::from(self.prefix))
            .unwrap_or(0);
        u128::from(v6_of(ip)) & keep == self.base & keep
    }
}

impl FromStr for ProxyNet {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let bad = || format!("trusted_proxies entry `{text}` is not an address or address/prefix");
        let (addr, bits) = text
            .split_once('/')
            .map_or((text, None), |(a, b)| (a, Some(b)));
        let ip: IpAddr = addr.parse().map_err(|_| bad())?;
        let max = if ip.is_ipv4() { 32 } else { 128 };
        let bits = match bits {
            Some(bits) => bits.parse::<u8>().map_err(|_| bad())?,
            None => max,
        };
        if bits > max {
            return Err(bad());
        }
        let prefix = if ip.is_ipv4() { bits + 96 } else { bits };
        Ok(ProxyNet {
            base: u128::from(v6_of(ip)),
            prefix,
        })
    }
}

impl<'de> Deserialize<'de> for ProxyNet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(serde::de::Error::custom)
    }
}

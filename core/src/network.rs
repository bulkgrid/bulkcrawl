//! Address policy shared by the local HTTP and browser transports.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use url::Url;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    /// Local development is allowed, but metadata/link-local targets are not.
    Local,
    Public,
}

impl Policy {
    pub fn allows(self, ip: IpAddr) -> bool {
        // Do not allow mapped addresses to bypass the IPv4 checks.
        let ip = match ip {
            IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            _ => ip,
        };
        let safe = match ip {
            IpAddr::V4(v4) => {
                let [a, ..] = v4.octets();
                !v4.is_link_local()
                    && a != 0
                    && a < 224
                    && v4.octets() != [100, 100, 100, 200]
                    && v4.octets() != [168, 63, 129, 16]
            }
            IpAddr::V6(v6) => {
                let first = v6.segments()[0];
                !v6.is_unspecified() && !v6.is_multicast()
                    && first & 0xffc0 != 0xfe80
                    && v6 != "fd00:ec2::254".parse::<std::net::Ipv6Addr>().unwrap()
                    // Reject deprecated/translation ranges rather than letting
                    // embedded IPv4 addresses evade the policy.
                    && (v6.is_loopback() || first & 0xfe00 == 0xfc00 || first >> 13 == 1)
                    && first != 0x2002
                    && !(first == 0x2001 && v6.segments()[1] == 0)
            }
        };
        safe && (self == Self::Local || crate::public_http::public_ip(ip))
    }

    pub fn check_url(self, input: &str) -> Result<Url> {
        let url = Url::parse(input)?;
        self.check_parsed(&url)?;
        Ok(url)
    }

    pub(crate) fn check_parsed(self, url: &Url) -> Result<()> {
        ensure!(
            matches!(url.scheme(), "http" | "https" | "ws" | "wss")
                && url.username().is_empty()
                && url.password().is_none(),
            "Network policy requires a web URL without credentials"
        );
        let host = url.host_str().unwrap_or("").trim_matches(['[', ']']);
        ensure!(!host.is_empty(), "Missing network host");
        let normalized = host.trim_end_matches('.').to_ascii_lowercase();
        ensure!(
            !matches!(
                normalized.as_str(),
                "metadata.google.internal" | "metadata.goog" | "instance-data.ec2.internal"
            ),
            "Network policy blocked a metadata host"
        );
        if let Ok(ip) = host.parse() {
            ensure!(
                self.allows(ip),
                "Network policy blocked a restricted address"
            );
        }
        Ok(())
    }

    pub fn check_addresses(self, addresses: &[SocketAddr]) -> Result<()> {
        ensure!(
            !addresses.is_empty() && addresses.iter().all(|a| self.allows(a.ip())),
            "Network policy blocked a restricted address"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn metadata_and_address_encodings_cannot_bypass_policy() {
        for value in [
            "169.254.169.254",
            "169.254.170.2",
            "100.100.100.200",
            "168.63.129.16",
            "fd00:ec2::254",
            "fe80::1",
            "::ffff:169.254.169.254",
            "::",
            "0.0.0.0",
            "224.0.0.1",
            "64:ff9b::a9fe:a9fe",
        ] {
            assert!(!Policy::Local.allows(value.parse().unwrap()), "{value}");
            assert!(!Policy::Public.allows(value.parse().unwrap()), "{value}");
        }
        for value in ["127.0.0.1", "10.0.0.1", "192.168.1.1", "::1", "fd12::1"] {
            assert!(Policy::Local.allows(value.parse().unwrap()), "{value}");
            assert!(!Policy::Public.allows(value.parse().unwrap()), "{value}");
        }
        for value in [
            "http://2852039166/",
            "http://0xa9fea9fe/",
            "http://metadata.google.internal./",
        ] {
            assert!(Policy::Local.check_url(value).is_err(), "{value}");
        }
        assert!(
            Policy::Public
                .check_addresses(&[
                    "8.8.8.8:443".parse().unwrap(),
                    "127.0.0.1:443".parse().unwrap()
                ])
                .is_err()
        );
    }
}

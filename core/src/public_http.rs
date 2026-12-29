use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::time::{Duration, Instant};

use flate2::read::MultiGzDecoder;
use url::Url;

const MAX_DOCUMENT_BYTES: usize = 5 * 1024 * 1024;

pub(crate) fn public_url(input: &str) -> Option<Url> {
    let url = Url::parse(input).ok()?;
    crate::network::Policy::Public.check_parsed(&url).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

pub(crate) fn public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            let [a, b, c, _] = ip.octets();
            !(ip.is_private()
                || ip.is_loopback()
                || ip.is_link_local()
                || ip.is_documentation()
                || a == 0
                || a >= 224
                || (a == 100 && (64..128).contains(&b))
                || (a == 192 && b == 0 && c == 0)
                || (a == 198 && (18..=19).contains(&b)))
        }
        IpAddr::V6(ip) => {
            let [first, second, ..] = ip.segments();
            first >> 13 == 1
                && first != 0x2002
                && !(first == 0x2001 && (second < 0x0200 || second == 0x0db8))
        }
    }
}

pub(crate) fn resolve_public(netloc: &str) -> io::Result<Vec<SocketAddr>> {
    let addresses: Vec<_> = netloc.to_socket_addrs()?.collect();
    if crate::network::Policy::Public
        .check_addresses(&addresses)
        .is_err()
        || addresses.iter().any(|a| !public_ip(a.ip()))
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Cannot fetch non-public network addresses",
        ));
    }
    Ok(addresses)
}

fn bounded_read(reader: impl Read) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_DOCUMENT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_DOCUMENT_BYTES).then_some(bytes)
}

pub(crate) struct PublicHttp(ureq::Agent);

impl PublicHttp {
    pub(crate) fn new() -> Self {
        Self(
            ureq::AgentBuilder::new()
                .try_proxy_from_env(false)
                .resolver(resolve_public)
                .redirects(0)
                .build(),
        )
    }

    pub(crate) fn read(&self, url: &Url, deadline: Instant) -> Option<String> {
        let deadline = deadline.min(Instant::now() + Duration::from_secs(10));
        let mut current = url.clone();
        for _ in 0..=5 {
            let remaining = deadline.checked_duration_since(Instant::now())?;
            if remaining.is_zero() {
                return None;
            }
            let response = self
                .0
                .get(current.as_str())
                .timeout(remaining)
                .set("User-Agent", "BulkgridBot")
                .set("Accept", "application/xml,text/xml,text/plain")
                .call()
                .ok()?;
            if matches!(response.status(), 301 | 302 | 303 | 307 | 308) {
                let target = current.join(response.header("location")?).ok()?;
                current = public_url(target.as_str())?;
                continue;
            }
            if !(200..300).contains(&response.status()) {
                return None;
            }
            let bytes = bounded_read(response.into_reader())?;
            let bytes = if bytes.starts_with(&[0x1f, 0x8b]) {
                bounded_read(MultiGzDecoder::new(bytes.as_slice()))?
            } else {
                bytes
            };
            return Some(String::from_utf8_lossy(&bytes).into_owned());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn restricts_the_addresses_used_by_the_socket() {
        for ip in [
            "127.0.0.1",
            "::ffff:8.8.8.8",
            "192.0.0.24",
            "198.19.255.255",
            "2001:10::1",
            "2001:1ff::",
            "2002::",
            "::1",
        ] {
            assert!(!public_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "2606:4700:4700::1111"] {
            assert!(public_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(resolve_public("127.0.0.1:80").is_err());
    }
    #[test]
    fn checks_redirect_schemes_and_credentials() {
        for invalid in [
            "file:///etc/hosts",
            "http://u:p@example.com",
            "ftp://example.com/",
        ] {
            assert!(public_url(invalid).is_none());
        }
    }
}

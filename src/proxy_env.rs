//! Optional environment-backed proxy fallback, shared by every binding.
use anyhow::{Result, bail, ensure};
use bulkcrawl_core::contract::WebCrawlerProxy;
use serde::Deserialize;
use std::collections::HashSet;
use url::Url;

const MAX_PROXIES: usize = 4096;

#[derive(Deserialize)]
#[serde(untagged)]
enum Entry {
    Fields(WebCrawlerProxy),
    Url(String),
}

pub fn from_env(options: &crate::CrawlOptions) -> Result<Vec<WebCrawlerProxy>> {
    // Explicit routing and caller-owned fallback take precedence over defaults.
    if options.proxy.is_some() || options.http_only || options.defer_challenge_to_proxy {
        return Ok(vec![]);
    }
    match std::env::var("PROXY") {
        Ok(raw) => parse(&raw),
        Err(std::env::VarError::NotPresent) => Ok(vec![]),
        Err(_) => bail!("PROXY must contain valid UTF-8"),
    }
}

fn parse(raw: &str) -> Result<Vec<WebCrawlerProxy>> {
    ensure!(raw.len() <= 1024 * 1024, "PROXY configuration is too large");
    let raw = raw.trim();
    if raw.is_empty() {
        return Ok(vec![]);
    }
    let entries: Vec<Entry> = match raw.as_bytes()[0] {
        b'[' => {
            serde_json::from_str(raw).map_err(|_| anyhow::anyhow!("Invalid PROXY JSON list"))?
        }
        b'{' => vec![
            serde_json::from_str(raw).map_err(|_| anyhow::anyhow!("Invalid PROXY JSON object"))?,
        ],
        _ => raw
            .split(['\n', ',', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| Entry::Url(s.to_owned()))
            .collect(),
    };
    ensure!(
        entries.len() <= MAX_PROXIES,
        "PROXY supports at most {MAX_PROXIES} entries"
    );
    let mut proxies = vec![];
    let mut seen = HashSet::new();
    for (index, entry) in entries.into_iter().enumerate() {
        // Never attach parse errors or input values: either can expose credentials.
        let expanded =
            expand(entry).map_err(|_| anyhow::anyhow!("Invalid PROXY entry {}", index + 1))?;
        for proxy in expanded {
            let key = (
                proxy.server.clone(),
                proxy.username.clone(),
                proxy.password.clone(),
            );
            if seen.insert(key) {
                proxies.push(proxy);
                ensure!(
                    proxies.len() <= MAX_PROXIES,
                    "PROXY supports at most {MAX_PROXIES} entries"
                );
            }
        }
    }
    Ok(proxies)
}

fn expand(entry: Entry) -> Result<Vec<WebCrawlerProxy>> {
    let (server, fields) = match entry {
        Entry::Fields(proxy) => (proxy.server.clone(), Some(proxy)),
        Entry::Url(url) => (url, None),
    };
    let server = server.trim();
    ensure!(
        fields.is_none() || !server.contains(['?', '#']),
        "Structured proxy server must be an origin"
    );
    let server = if server.contains("://") {
        server.to_owned()
    } else {
        format!("http://{server}")
    };
    // TypeScript also accepts host:10001-10003 and discards URL query metadata.
    let authority = server
        .split_once('?')
        .map_or(server.as_str(), |(head, _)| head);
    let servers = if let Some((prefix, ports)) = authority.rsplit_once(':') {
        if let Some((start, end)) = ports.split_once('-') {
            let start: u16 = start.parse()?;
            let end: u16 = end.parse()?;
            ensure!(
                start > 0 && end >= start && usize::from(end - start) < MAX_PROXIES,
                "Invalid proxy port range"
            );
            (start..=end)
                .map(|port| format!("{prefix}:{port}"))
                .collect()
        } else {
            vec![server]
        }
    } else {
        vec![server]
    };
    servers
        .into_iter()
        .map(|server| {
            let url = Url::parse(&server)?;
            let proxy = if let Some(fields) = &fields {
                // Structured entries require a clean origin and separate credentials.
                let proxy = WebCrawlerProxy {
                    server: url.to_string().trim_end_matches('/').into(),
                    ..fields.clone()
                };
                crate::proxy::validate(Some(&proxy))?;
                proxy
            } else {
                let decode = |value: &str| -> Result<String> {
                    let bytes = value.as_bytes();
                    ensure!(
                        !bytes.iter().enumerate().any(|(i, b)| *b == b'%'
                            && !bytes
                                .get(i + 1..i + 3)
                                .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))),
                        "Invalid credential encoding"
                    );
                    Ok(percent_encoding::percent_decode_str(value)
                        .decode_utf8()?
                        .into_owned())
                };
                WebCrawlerProxy {
                    server: url.origin().ascii_serialization(),
                    username: (!url.username().is_empty())
                        .then(|| decode(url.username()))
                        .transpose()?,
                    password: url.password().map(decode).transpose()?,
                }
            };
            // Origin serialization does not support SOCKS; preserve its host/port.
            let proxy = if fields.is_none() && url.scheme() == "socks5" {
                WebCrawlerProxy {
                    server: format!(
                        "socks5://{}:{}",
                        url.host()
                            .ok_or_else(|| anyhow::anyhow!("Missing proxy host"))?,
                        url.port()
                            .ok_or_else(|| anyhow::anyhow!("Missing proxy port"))?
                    ),
                    ..proxy
                }
            } else {
                proxy
            };
            ensure!(
                url.port_or_known_default().is_some_and(|port| port > 0),
                "Missing proxy port"
            );
            crate::proxy::validate(Some(&proxy))?;
            Ok(proxy)
        })
        .collect()
}

pub fn select<'a>(
    proxies: &'a [WebCrawlerProxy],
    url: &str,
    client_id: Option<u64>,
) -> &'a WebCrawlerProxy {
    let host = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_default();
    let seed = format!("{}:{host}", client_id.unwrap_or(0));
    let hash = seed.encode_utf16().fold(2166136261u32, |hash, unit| {
        (hash ^ u32::from(unit)).wrapping_mul(16777619)
    });
    &proxies[hash as usize % proxies.len()]
}

pub fn can_retry(result: &crate::CrawlResult) -> bool {
    let Some(data) = result.data.as_ref().filter(|_| !result.success) else {
        return false;
    };
    let statuses = [
        Some(data.status),
        data.access_block
            .as_ref()
            .and_then(|block| block.status_code),
    ];
    !statuses
        .iter()
        .any(|status| matches!(status, Some(401 | 429)))
        && (statuses.contains(&Some(403))
            || crate::access::is_browser_challenge(data.access_block.as_ref()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_credentials_are_literal_and_entries_are_deduplicated() {
        let raw = r#"[{"server":"http://proxy.test:10001","username":"user","password":"p@ss:,;word"},{"server":"http://proxy.test:10001","username":"user","password":"p@ss:,;word"}]"#;
        let proxies = parse(raw).unwrap();
        assert_eq!(proxies.len(), 1);
        assert_eq!(proxies[0].password.as_deref(), Some("p@ss:,;word"));
        assert_eq!(parse(r#"{"server":"proxy.test:10001"}"#).unwrap().len(), 1);
        assert!(parse("").unwrap().is_empty());
        assert!(parse("[]").unwrap().is_empty());
    }

    #[test]
    fn accepts_url_lists_ranges_and_encoded_credentials() {
        for raw in [
            "user:p%40ss%3Aword@proxy.test:10001-10003?session=1",
            r#"["http://user:p%40ss%3Aword@proxy.test:10001-10003"]"#,
        ] {
            let proxies = parse(raw).unwrap();
            assert_eq!(proxies.len(), 3);
            assert_eq!(proxies[0].server, "http://proxy.test:10001");
            assert_eq!(proxies[2].server, "http://proxy.test:10003");
            assert_eq!(proxies[0].password.as_deref(), Some("p@ss:word"));
        }
        let proxies =
            parse("proxy.test:10001,proxy.test:10002;proxy.test:10003\nproxy.test:10001").unwrap();
        assert_eq!(proxies.len(), 3);
        assert_eq!(
            parse("socks5://[::1]:1080").unwrap()[0].server,
            "socks5://[::1]:1080"
        );
        assert_eq!(
            parse(r#"[{"server":"proxy.test:10001-10002","password":"@"}]"#)
                .unwrap()
                .len(),
            2
        );
        assert!(std::ptr::eq(
            select(&proxies, "https://example.com/a", Some(7)),
            select(&proxies, "https://example.com/b", Some(7))
        ));
    }

    #[test]
    fn errors_never_include_credentials_and_ranges_are_bounded() {
        for raw in [
            r#"[{"server":"http://proxy.test:10001","password":"secret","typo":true}]"#,
            "http://user:secret@proxy.test:99999",
            "socks5://user:secret@proxy.test:10001",
            "http://user:secret@proxy.test:1-65535",
            "http://user:secret@proxy.test:10002-10001",
            "http://user:secret%XY@proxy.test:10001",
            "file:///secret",
            "[secret",
        ] {
            let error = parse(raw)
                .err()
                .expect("invalid proxy accepted")
                .to_string();
            assert!(!error.contains("secret"), "{error}");
        }
    }

    #[test]
    fn retry_policy_matches_direct_first_application_policy() {
        let options: crate::CrawlOptions = serde_json::from_str("{}").unwrap();
        for (status, challenge, expected) in [
            (200, false, false),
            (200, true, true),
            (403, false, true),
            (503, true, true),
            (401, true, false),
            (429, true, false),
            (500, false, false),
        ] {
            let response = crate::access::AccessResponse {
                status: Some(status),
                content_type: Some("text/html".into()),
                content: if challenge {
                    "Please enable JS and disable any ad blocker"
                } else {
                    "<p>Article</p>"
                }
                .into(),
                ..Default::default()
            };
            let data =
                bulkcrawl_core::http_crawl::data("https://example.com", response, &options, 0);
            let result = crate::CrawlResult::from_response("https://example.com", Ok(data));
            assert_eq!(
                can_retry(&result),
                expected,
                "status={status}, challenge={challenge}"
            );
        }
    }
}

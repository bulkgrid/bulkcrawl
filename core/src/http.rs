//! HTTP text fetching shared by native bindings. No browser or JS runtime.
use std::collections::{BTreeMap, VecDeque};
use std::io::{Cursor, Read};
use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub use crate::discovery_io::DirectClient;
use anyhow::{Result, anyhow, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use flate2::read::{MultiGzDecoder, ZlibDecoder};
use serde::{Deserialize, Serialize};
use url::Url;

#[derive(Clone, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct FetchTextOptions {
    /// Validate each HTTP hop and the actual addresses used to open sockets.
    #[serde(skip)]
    pub network_policy: Option<crate::network::Policy>,
    #[serde(skip)]
    pub request_rules: Option<Arc<crate::robots::CrawlPolicy>>,
    /// Internal transport reuse, owned by a crawler client rather than global.
    #[serde(skip)]
    pub connection_pool: Option<Arc<ConnectionPool>>,
    #[serde(skip)]
    pub head_only: bool,
    #[serde(skip)]
    pub skip_zip_archives: bool,
    #[serde(skip)]
    pub binary_body: bool,
    #[serde(skip)]
    pub download_policy: bool,
    #[serde(skip)]
    pub policy_context: Option<(String, BTreeMap<String, String>)>,
    pub timeout_ms: u64,
    pub proxy: Option<crate::contract::WebCrawlerProxy>,
    pub headers: BTreeMap<String, String>,
    pub user_agent: Option<String>,
    pub accept: Option<String>,
    pub follow_redirects: bool,
    pub method: Method,
    pub max_response_bytes: Option<u64>,
    pub public_only: bool,
    pub decompress_gzip: bool,
}

impl Default for FetchTextOptions {
    fn default() -> Self {
        Self {
            network_policy: None,
            request_rules: None,
            connection_pool: None,
            head_only: false,
            skip_zip_archives: false,
            binary_body: false,
            download_policy: false,
            policy_context: None,
            timeout_ms: 15_000,
            proxy: None,
            headers: BTreeMap::new(),
            user_agent: None,
            accept: None,
            follow_redirects: true,
            method: Method::Get,
            max_response_bytes: None,
            public_only: false,
            decompress_gzip: false,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub enum Method {
    #[default]
    #[serde(rename = "GET")]
    Get,
    #[serde(rename = "HEAD")]
    Head,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FetchTextResult<T = String> {
    pub content: T,
    pub content_type: Option<String>,
    pub headers: BTreeMap<String, String>,
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub final_url: Option<String>,
    pub response_time_ms: u64,
}

impl FetchTextOptions {
    /// Direct HTTP can enforce the same policy at resolution time and keep
    /// sockets alive. An upstream proxy still needs the checked proxy relay.
    pub fn for_crawl(options: &crate::contract::CrawlOptions) -> Self {
        let relay = options
            .transport_proxy
            .as_ref()
            .filter(|_| options.proxy.is_some());
        let network_policy = options.network_policy.filter(|_| relay.is_none());
        let proxy = relay.or(options.proxy.as_ref()).cloned();
        Self {
            network_policy,
            proxy,
            request_rules: options.request_rules.clone(),
            timeout_ms: options.timeout,
            headers: options.headers.clone(),
            user_agent: options.user_agent.clone(),
            ..Default::default()
        }
    }

    pub fn validate(&self) -> Result<()> {
        if let Some(limit) = self.max_response_bytes {
            ensure!(
                limit > 0 && limit <= 9_007_199_254_740_991,
                "maxResponseBytes must be a positive safe integer"
            );
        }
        ensure!(
            self.timeout_ms <= i32::MAX as u64,
            "Invalid timeout in milliseconds"
        );
        Ok(())
    }
}

fn check(cancelled: &AtomicBool, deadline: Instant) -> Result<()> {
    ensure!(!cancelled.load(Ordering::Relaxed), "Fetch cancelled");
    ensure!(Instant::now() < deadline, "Fetch timed out");
    Ok(())
}

pub(crate) fn checked_url(input: &str, public_only: bool) -> Result<Url> {
    let mut url = Url::parse(input)?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.username().is_empty()
            && url.password().is_none(),
        "Expected an HTTP(S) URL without credentials"
    );
    if public_only && let Some(host) = url.host() {
        let ip = match host {
            url::Host::Ipv4(ip) => Some(ip.into()),
            url::Host::Ipv6(ip) => Some(ip.into()),
            _ => None,
        };
        if let Some(ip) = ip {
            ensure!(
                super::public_http::public_ip(ip),
                "Cannot fetch non-public network addresses"
            );
        }
    }
    url.set_fragment(None);
    Ok(url)
}

pub(crate) fn request_headers(options: &FetchTextOptions) -> BTreeMap<String, String> {
    let mut headers = options.headers.clone();
    for (upper, lower, value) in [
        ("User-Agent", "user-agent", &options.user_agent),
        ("Accept", "accept", &options.accept),
    ] {
        if let Some(value) = value.as_ref().filter(|s| !s.is_empty())
            && !headers.contains_key(upper)
            && !headers.contains_key(lower)
        {
            headers.insert(upper.into(), value.clone());
        }
    }
    headers
}

fn read_bounded(
    mut reader: impl Read,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<Vec<u8>> {
    let mut output = Vec::new();
    let mut check_download = options.policy_context.as_ref();
    let mut buffer = [0; 8192];
    loop {
        check(cancelled, deadline)?;
        let count = reader.read(&mut buffer)?;
        check(cancelled, deadline)?;
        if count == 0 {
            break;
        }
        if let Some(limit) = options.max_response_bytes {
            ensure!(
                output.len() as u64 + count as u64 <= limit,
                "Response exceeds the {limit} byte limit"
            );
        }
        output.extend_from_slice(&buffer[..count]);
        if let Some((url, headers)) = check_download
            && output.len() >= 512
        {
            // A recognized HTML prefix cannot change as more data arrives.
            if crate::download::html(&output) {
                check_download = None;
            } else if crate::download::classify(url, headers, &output, false)
                == crate::download::Decision::Skip
            {
                break;
            }
        }
    }
    Ok(output)
}

fn decode_body(
    response: ureq::Response,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<Vec<u8>> {
    if options.method == Method::Head {
        return Ok(Vec::new());
    }
    let encoding = response
        .header("content-encoding")
        .unwrap_or("")
        .trim()
        .to_lowercase();
    decode_bytes(
        response.into_reader(),
        &encoding,
        options,
        cancelled,
        deadline,
    )
}

#[cfg(test)]
fn decode_reader(
    reader: Box<dyn Read>,
    encoding: &str,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<String> {
    Ok(body_text(
        decode_bytes(reader, encoding, options, cancelled, deadline)?,
        options,
    ))
}

pub(crate) fn decode_bytes(
    mut reader: Box<dyn Read>,
    encoding: &str,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> Result<Vec<u8>> {
    // Decode Content-Encoding before applying the decoded-body limit, keeping
    // the wire headers intact (ureq's automatic gzip feature removes them).
    for encoding in encoding.split(',').rev().map(str::trim) {
        reader = match encoding {
            "" | "identity" => reader,
            "gzip" | "x-gzip" => Box::new(MultiGzDecoder::new(reader)),
            "deflate" => Box::new(ZlibDecoder::new(reader)),
            "br" => Box::new(brotli_decompressor::Decompressor::new(reader, 4096)),
            other => bail!("Unsupported Content-Encoding: {other}"),
        };
    }
    if options.head_only {
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 8192];
        loop {
            check(cancelled, deadline)?;
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            bytes.extend_from_slice(&buffer[..count]);
            if let Some(end) = bytes
                .windows(7)
                .position(|w| w.eq_ignore_ascii_case(b"</head>"))
            {
                bytes.truncate(end + 7);
                return Ok(bytes);
            }
            if bytes.len() >= 65536 {
                break;
            }
        }
        let text = String::from_utf8_lossy(&bytes);
        return Ok(
            String::from_utf16_lossy(&text.encode_utf16().take(10240).collect::<Vec<_>>())
                .into_bytes(),
        );
    }
    let mut bytes = read_bounded(reader, options, cancelled, deadline)?;
    if options.decompress_gzip && bytes.starts_with(&[0x1f, 0x8b]) {
        bytes = read_bounded(
            MultiGzDecoder::new(Cursor::new(bytes)),
            options,
            cancelled,
            deadline,
        )?;
    }
    Ok(bytes)
}

pub(crate) fn body_text(bytes: Vec<u8>, options: &FetchTextOptions) -> String {
    if options.binary_body && !options.head_only && options.method != Method::Head {
        return STANDARD.encode(bytes);
    }
    let mut content = String::from_utf8(bytes)
        .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    if !options.head_only
        && options.max_response_bytes.is_none()
        && !options.decompress_gzip
        && content.starts_with('\u{feff}')
    {
        content.remove(0);
    }
    content
}

impl<T> FetchTextResult<T> {
    pub fn map_body<U>(self, f: impl FnOnce(T) -> U) -> FetchTextResult<U> {
        FetchTextResult {
            content: f(self.content),
            content_type: self.content_type,
            headers: self.headers,
            status: self.status,
            final_url: self.final_url,
            response_time_ms: self.response_time_ms,
        }
    }
}

#[cfg(test)]
fn fetch_with(
    input: &str,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
    send: impl FnMut(&Url, &BTreeMap<String, String>, Duration) -> Result<ureq::Response>,
) -> Result<FetchTextResult> {
    Ok(fetch_bytes_with(input, options, cancelled, send)?
        .map_body(|bytes| body_text(bytes, options)))
}

fn fetch_bytes_with(
    input: &str,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
    mut send: impl FnMut(&Url, &BTreeMap<String, String>, Duration) -> Result<ureq::Response>,
) -> Result<FetchTextResult<Vec<u8>>> {
    options.validate()?;
    let start = Instant::now();
    let deadline = start + Duration::from_millis(options.timeout_ms);
    let mut current = checked_url(input, options.public_only)?;
    let mut headers = request_headers(options);
    if options.network_policy.is_some() {
        // The relay normally supplies Host and filters proxy-only headers.
        headers.retain(|name, _| {
            !matches!(
                name.to_ascii_lowercase().as_str(),
                "host" | "proxy-authorization" | "proxy-connection" | "connection"
            )
        });
    }
    for redirects in 0..=20 {
        check(cancelled, deadline)?;
        if let Some(policy) = options.network_policy {
            policy.check_parsed(&current)?;
        }
        if let Some(rules) = &options.request_rules {
            rules.check(&current, options, cancelled, deadline)?;
        }
        let response = send(
            &current,
            &headers,
            deadline.saturating_duration_since(Instant::now()),
        )?;
        check(cancelled, deadline)?;
        if options.follow_redirects
            && matches!(response.status(), 301 | 302 | 303 | 307 | 308)
            && let Some(location) = response.header("location")
        {
            ensure!(redirects < 20, "Too many redirects");
            let target = checked_url(current.join(location)?.as_str(), options.public_only)?;
            if current.origin() != target.origin() {
                headers.retain(|name, _| {
                    !matches!(
                        name.to_ascii_lowercase().as_str(),
                        "authorization" | "proxy-authorization" | "cookie" | "host"
                    )
                });
            }
            current = target;
            continue;
        }
        let status = response.status();
        let content_type = response.header("content-type").map(str::to_owned);
        let headers: BTreeMap<String, String> = response
            .headers_names()
            .into_iter()
            .map(|key| {
                let value = response.all(&key).join(", ");
                (key.to_ascii_lowercase(), value)
            })
            .collect();
        let mut effective = options.clone();
        if options.download_policy && (200..300).contains(&status) {
            effective.policy_context = Some((current.to_string(), headers.clone()));
        }
        let content = if options.skip_zip_archives
            && crate::urls::is_zip_response(current.as_str(), &headers)
        {
            Vec::new()
        } else {
            decode_body(response, &effective, cancelled, deadline)?
        };
        return Ok(FetchTextResult {
            content,
            content_type,
            headers,
            status,
            final_url: (current.as_str() != input).then(|| current.to_string()),
            response_time_ms: start.elapsed().as_millis() as u64,
        });
    }
    unreachable!("redirect limit handled above")
}

#[derive(PartialEq, Eq)]
struct AgentKey {
    proxy: Option<String>,
    public_only: bool,
    network_policy: Option<crate::network::Policy>,
}

/// Bounded, client-scoped transport reuse. Request headers are never stored in
/// an agent, and this crate builds ureq without a cookie jar.
#[derive(Default)]
pub struct ConnectionPool(Mutex<VecDeque<(AgentKey, ureq::Agent)>>);
impl ConnectionPool {
    pub fn clear(&self) {
        self.0.lock().unwrap().clear();
    }

    fn agent(&self, options: &FetchTextOptions) -> Result<ureq::Agent> {
        // Connection-bound authentication must not cross request identities.
        if options.headers.keys().any(|key| {
            matches!(
                key.to_ascii_lowercase().as_str(),
                "authorization" | "proxy-authorization" | "cookie"
            )
        }) || options
            .proxy
            .as_ref()
            .is_some_and(|p| p.username.is_some() || p.password.is_some())
        {
            return build_agent(options);
        }
        let key = AgentKey {
            proxy: options.proxy.as_ref().map(|p| p.server.clone()),
            public_only: options.public_only,
            network_policy: options.network_policy,
        };
        let mut agents = self.0.lock().unwrap();
        if let Some(index) = agents.iter().position(|(existing, _)| *existing == key) {
            let entry = agents.remove(index).unwrap();
            let agent = entry.1.clone();
            agents.push_back(entry);
            return Ok(agent);
        }
        let agent = build_agent(options)?;
        if agents.len() == 4 {
            agents.pop_front();
        }
        agents.push_back((key, agent.clone()));
        Ok(agent)
    }
}

fn build_agent(options: &FetchTextOptions) -> Result<ureq::Agent> {
    let mut builder = ureq::AgentBuilder::new()
        .try_proxy_from_env(false)
        .max_idle_connections(16)
        .max_idle_connections_per_host(16)
        .redirects(0);
    if let Some(proxy) = &options.proxy {
        ensure!(
            !options.public_only,
            "Public address validation cannot be combined with a proxy"
        );
        let url = Url::parse(&proxy.server).map_err(|_| anyhow!("Invalid proxy server URL"))?;
        ensure!(
            url.scheme() == "http"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none(),
            "HTTP fetching requires an HTTP proxy origin without embedded credentials"
        );
        let username = proxy.username.as_deref().unwrap_or("");
        let password = proxy.password.as_deref().unwrap_or("");
        ensure!(
            !username.contains(':'),
            "Proxy username cannot contain a colon"
        );
        // ureq parses credentials itself and does not URL-decode userinfo.
        let server = if proxy.username.is_some() || proxy.password.is_some() {
            format!(
                "http://{username}:{password}@{}:{}",
                url.host_str().unwrap(),
                url.port_or_known_default().unwrap()
            )
        } else {
            proxy.server.clone()
        };
        builder = builder
            .proxy(ureq::Proxy::new(server).map_err(|_| anyhow!("Invalid proxy configuration"))?);
    }
    if let Some(policy) = options.network_policy {
        ensure!(
            options.proxy.is_none() && !options.public_only,
            "Direct network policy requires a dedicated resolver"
        );
        builder = builder.resolver(move |netloc: &str| {
            // Return the checked socket addresses directly. Never resolve a
            // second time between checking the address and connecting to it.
            let addresses: Vec<_> = netloc.to_socket_addrs()?.collect();
            policy.check_addresses(&addresses).map_err(|error| {
                std::io::Error::new(std::io::ErrorKind::PermissionDenied, error)
            })?;
            Ok(addresses)
        });
    } else if options.public_only {
        builder = builder.resolver(super::public_http::resolve_public);
    }
    Ok(builder.build())
}

pub fn fetch_text_content(
    input: &str,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
) -> Result<FetchTextResult> {
    Ok(fetch_bytes(input, options, cancelled)?.map_body(|bytes| body_text(bytes, options)))
}

/// Fetch decoded bytes for native consumers. Only actual file output needs Base64.
pub fn fetch_bytes(
    input: &str,
    options: &FetchTextOptions,
    cancelled: &AtomicBool,
) -> Result<FetchTextResult<Vec<u8>>> {
    let agent = match &options.connection_pool {
        Some(pool) => pool.agent(options)?,
        None => build_agent(options)?,
    };
    fetch_bytes_with(input, options, cancelled, |url, headers, remaining| {
        let mut request = agent
            .request(
                if options.method == Method::Head {
                    "HEAD"
                } else {
                    "GET"
                },
                url.as_str(),
            )
            .timeout(remaining)
            .set("Accept-Encoding", "gzip, deflate");
        for (key, value) in headers {
            request = request.set(key, value);
        }
        // ureq authenticates HTTPS CONNECT itself; plain HTTP forwarding needs
        // this header. Never attach proxy credentials inside an HTTPS tunnel.
        if url.scheme() == "http"
            && let Some(proxy) = &options.proxy
            && (proxy.username.is_some() || proxy.password.is_some())
        {
            let auth = STANDARD.encode(format!(
                "{}:{}",
                proxy.username.as_deref().unwrap_or(""),
                proxy.password.as_deref().unwrap_or("")
            ));
            request = request.set("Proxy-Authorization", &format!("Basic {auth}"));
        }
        match request.call() {
            Ok(response) | Err(ureq::Error::Status(_, response)) => Ok(response),
            Err(error) => Err(anyhow!(error)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::Policy;
    use std::io::Write;

    #[test]
    fn direct_guard_checks_redirects_and_does_not_forward_proxy_headers() {
        let mut crawl: crate::contract::CrawlOptions = serde_json::from_str(
            r#"{"networkPolicy":"local","headers":{"Host":"other.test","Proxy-Authorization":"hidden","Accept":"text/html"}}"#
        ).unwrap();
        crawl.transport_proxy = Some(crate::contract::WebCrawlerProxy {
            server: "http://127.0.0.1:7777".into(),
            username: None,
            password: None,
        });
        let options = FetchTextOptions::for_crawl(&crawl);
        assert_eq!(options.network_policy, Some(Policy::Local));
        assert!(options.proxy.is_none());
        let mut calls = 0;
        let result = fetch_with(
            "http://example.test/",
            &options,
            &AtomicBool::new(false),
            |_, headers, _| {
                calls += 1;
                assert_eq!(headers.get("Accept").unwrap(), "text/html");
                assert!(!headers.contains_key("Host"));
                assert!(!headers.contains_key("Proxy-Authorization"));
                Ok("HTTP/1.1 302 Found\r\nLocation: http://169.254.169.254/\r\n\r\n".parse()?)
            },
        );
        assert!(
            result
                .unwrap_err()
                .to_string()
                .contains("restricted address")
        );
        assert_eq!(calls, 1);
        crawl.proxy = Some(crate::contract::WebCrawlerProxy {
            server: "http://upstream.test:8080".into(),
            username: None,
            password: None,
        });
        let proxied = FetchTextOptions::for_crawl(&crawl);
        assert_eq!(proxied.proxy.unwrap().server, "http://127.0.0.1:7777");
        assert!(proxied.network_policy.is_none());
        crawl.transport_proxy = None;
        assert!(build_agent(&FetchTextOptions::for_crawl(&crawl)).is_err());
    }

    #[test]
    fn pooled_private_connection_cannot_bypass_public_only_resolver() {
        check_pool_isolation(None);
        check_pool_isolation(Some(Policy::Local));
    }

    fn check_pool_isolation(network_policy: Option<Policy>) {
        use std::io::{BufRead, BufReader};
        // Keep the hostname so the public resolvers must reject the connection.
        // Bind the first local address the client will try, including IPv6 on Windows.
        let address = ("localhost", 0)
            .to_socket_addrs()
            .unwrap()
            .find(|addr| addr.ip().is_loopback())
            .unwrap();
        let listener = std::net::TcpListener::bind(address).unwrap();
        let url = format!(
            "http://localhost:{}/",
            listener.local_addr().unwrap().port()
        );
        let server = std::thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(10)))
                .unwrap();
            let mut reader = BufReader::new(socket.try_clone().unwrap());
            for _ in 0..2 {
                let mut line = String::new();
                loop {
                    line.clear();
                    assert!(reader.read_line(&mut line).unwrap() > 0);
                    if line == "\r\n" {
                        break;
                    }
                }
                socket
                    .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok")
                    .unwrap();
            }
        });
        let mut options = FetchTextOptions {
            network_policy,
            connection_pool: Some(Arc::new(ConnectionPool::default())),
            timeout_ms: 5000,
            ..Default::default()
        };
        let cancelled = AtomicBool::new(false);
        assert_eq!(
            fetch_text_content(&url, &options, &cancelled)
                .unwrap()
                .content,
            "ok"
        );
        options.network_policy = Some(Policy::Public);
        assert!(fetch_text_content(&url, &options, &cancelled).is_err());
        options.network_policy = None;
        options.public_only = true;
        assert!(fetch_text_content(&url, &options, &cancelled).is_err());
        options.public_only = false;
        options.network_policy = network_policy;
        assert_eq!(
            fetch_text_content(&url, &options, &cancelled)
                .unwrap()
                .content,
            "ok"
        );
        server.join().unwrap();
    }

    #[test]
    fn matches_typescript_response_fixtures() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/http-contract.json")).unwrap();
        for case in cases {
            let options: FetchTextOptions =
                serde_json::from_value(case["options"].clone()).unwrap();
            let mut wire = format!("HTTP/1.1 {} Fixture\r\n", case["status"].as_u64().unwrap());
            for (name, value) in case["headers"].as_object().unwrap() {
                wire.push_str(&format!("{name}: {}\r\n", value.as_str().unwrap()));
            }
            wire.push_str("\r\n");
            wire.push_str(case["body"].as_str().unwrap());
            let url = case["url"].as_str().unwrap();
            let mut response = Some(wire.parse().unwrap());
            let result = fetch_with(url, &options, &AtomicBool::new(false), |current, _, _| {
                if let Some(target) = case.get("finalUrl").filter(|_| current.as_str() == url) {
                    return Ok(format!(
                        "HTTP/1.1 302 Found\r\nLocation: {}\r\n\r\n",
                        target.as_str().unwrap()
                    )
                    .parse()
                    .unwrap());
                }
                Ok(response.take().unwrap())
            });
            if let Some(error) = case.get("error") {
                assert_eq!(
                    result.unwrap_err().to_string(),
                    error.as_str().unwrap(),
                    "{}",
                    case["name"]
                );
            } else {
                let mut actual = serde_json::to_value(result.unwrap()).unwrap();
                actual.as_object_mut().unwrap().remove("responseTimeMs");
                assert_eq!(actual, case["expected"], "{}", case["name"]);
            }
        }
    }

    fn fixture(status: u16, body: &str) -> ureq::Response {
        ureq::Response::new(status, "fixture", body).unwrap()
    }
    fn run(options: FetchTextOptions, response: ureq::Response) -> Result<FetchTextResult> {
        let mut response = Some(response);
        fetch_with(
            "https://example.com/",
            &options,
            &AtomicBool::new(false),
            |_, _, _| Ok(response.take().unwrap()),
        )
    }

    #[test]
    fn keeps_error_status_and_body() {
        let result = run(FetchTextOptions::default(), fixture(404, "missing")).unwrap();
        assert_eq!(result.status, 404);
        assert_eq!(result.content, "missing");
        assert!(result.final_url.is_none());
    }

    #[test]
    fn follows_redirects_and_strips_cross_origin_credentials() {
        let options = FetchTextOptions {
            headers: BTreeMap::from([
                ("Authorization".into(), "secret".into()),
                ("Cookie".into(), "secret".into()),
            ]),
            ..Default::default()
        };
        let mut visits = 0;
        let result = fetch_with(
            "https://example.com/",
            &options,
            &AtomicBool::new(false),
            |url, headers, _| {
                visits += 1;
                if visits == 1 {
                    assert!(headers.contains_key("Authorization"));
                    Ok(
                        "HTTP/1.1 302 Found\r\nLocation: https://other.example/final\r\n\r\n"
                            .parse()
                            .unwrap(),
                    )
                } else {
                    assert_eq!(url.as_str(), "https://other.example/final");
                    assert!(headers.is_empty());
                    Ok(fixture(200, "ok"))
                }
            },
        )
        .unwrap();
        assert_eq!(
            result.final_url.as_deref(),
            Some("https://other.example/final")
        );
        assert_eq!(visits, 2);
    }

    #[test]
    fn manual_redirect_and_head_preserve_metadata() {
        let response =
            "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Type: text/html\r\n\r\nbody"
                .parse()
                .unwrap();
        let result = run(
            FetchTextOptions {
                follow_redirects: false,
                method: Method::Head,
                ..Default::default()
            },
            response,
        )
        .unwrap();
        assert_eq!(result.status, 302);
        assert_eq!(result.content, "");
        assert_eq!(result.headers["location"], "/final");
        assert_eq!(result.content_type.as_deref(), Some("text/html"));
    }

    #[test]
    fn bounds_decoded_gzip() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(b"hello").unwrap();
        let compressed = encoder.finish().unwrap();
        let decode = |limit| {
            decode_reader(
                Box::new(Cursor::new(compressed.clone())),
                "gzip",
                &FetchTextOptions {
                    max_response_bytes: Some(limit),
                    ..Default::default()
                },
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            )
        };
        assert_eq!(decode(5).unwrap(), "hello");
        assert!(decode(4).unwrap_err().to_string().contains("4 byte limit"));
    }

    #[test]
    fn validates_before_io_and_honors_precancellation() {
        for options in [
            FetchTextOptions {
                max_response_bytes: Some(0),
                ..Default::default()
            },
            FetchTextOptions {
                timeout_ms: 0,
                ..Default::default()
            },
        ] {
            assert!(
                fetch_with(
                    "https://example.com",
                    &options,
                    &AtomicBool::new(false),
                    |_, _, _| panic!("must not send")
                )
                .is_err()
            );
        }
        assert!(
            fetch_with(
                "https://example.com",
                &FetchTextOptions::default(),
                &AtomicBool::new(true),
                |_, _, _| panic!("must not send")
            )
            .is_err()
        );
        assert!(checked_url("http://127.0.0.1", true).is_err());
        assert!(checked_url("http://u:p@example.com", false).is_err());
    }

    #[test]
    fn matches_fetch_utf8_bom_branches_and_header_precedence() {
        assert_eq!(
            run(FetchTextOptions::default(), fixture(200, "\u{feff}hi"))
                .unwrap()
                .content,
            "hi"
        );
        assert_eq!(
            run(
                FetchTextOptions {
                    max_response_bytes: Some(10),
                    ..Default::default()
                },
                fixture(200, "\u{feff}hi")
            )
            .unwrap()
            .content,
            "\u{feff}hi"
        );
        let options = FetchTextOptions {
            user_agent: Some("fallback".into()),
            headers: BTreeMap::from([("user-agent".into(), "custom".into())]),
            ..Default::default()
        };
        assert_eq!(request_headers(&options), options.headers);
    }

    #[test]
    fn bounds_gzip_files_after_decompression_and_stops_on_cancellation() {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&vec![b'x'; 1000]).unwrap();
        let bytes = encoder.finish().unwrap();
        let decode = |limit| {
            decode_reader(
                Box::new(Cursor::new(bytes.clone())),
                "",
                &FetchTextOptions {
                    decompress_gzip: true,
                    max_response_bytes: Some(limit),
                    ..Default::default()
                },
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(1),
            )
        };
        assert_eq!(decode(1000).unwrap().len(), 1000);
        assert!(
            decode(100)
                .unwrap_err()
                .to_string()
                .contains("100 byte limit")
        );

        struct CancellingReader<'a>(&'a AtomicBool);
        impl Read for CancellingReader<'_> {
            fn read(&mut self, output: &mut [u8]) -> std::io::Result<usize> {
                self.0.store(true, Ordering::Relaxed);
                output[0] = b'x';
                Ok(1)
            }
        }
        let cancelled = AtomicBool::new(false);
        assert_eq!(
            read_bounded(
                CancellingReader(&cancelled),
                &FetchTextOptions::default(),
                &cancelled,
                Instant::now() + Duration::from_secs(1)
            )
            .unwrap_err()
            .to_string(),
            "Fetch cancelled"
        );
    }

    #[test]
    fn restricts_redirect_targets_and_redirect_count() {
        let mut calls = 0;
        let result = fetch_with(
            "https://example.com",
            &FetchTextOptions {
                public_only: true,
                ..Default::default()
            },
            &AtomicBool::new(false),
            |_, _, _| {
                calls += 1;
                Ok("HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1/\r\n\r\n"
                    .parse()
                    .unwrap())
            },
        );
        assert!(result.unwrap_err().to_string().contains("non-public"));
        assert_eq!(calls, 1);
        let mut calls = 0;
        let result = fetch_with(
            "https://example.com",
            &FetchTextOptions::default(),
            &AtomicBool::new(false),
            |_, _, _| {
                calls += 1;
                Ok("HTTP/1.1 302 Found\r\nLocation: /loop\r\n\r\n"
                    .parse()
                    .unwrap())
            },
        );
        assert_eq!(result.unwrap_err().to_string(), "Too many redirects");
        assert_eq!(calls, 21);
    }
}

#[cfg(test)]
mod brotli_tests {
    use super::*;
    use base64::Engine;
    #[test]
    fn decodes_brotli_and_stacked_encodings_with_decoded_limits() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/brotli-contract.json")).unwrap();
        for (field, encoding) in [("brotli", "br"), ("stacked", "br, gzip")] {
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(fixture[field].as_str().unwrap())
                .unwrap();
            let result = decode_reader(
                Box::new(Cursor::new(bytes.clone())),
                encoding,
                &FetchTextOptions::default(),
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(2),
            )
            .unwrap();
            assert_eq!(result, fixture["content"].as_str().unwrap());
            let opts = FetchTextOptions {
                max_response_bytes: Some(10),
                ..Default::default()
            };
            assert!(
                decode_reader(
                    Box::new(Cursor::new(bytes)),
                    encoding,
                    &opts,
                    &AtomicBool::new(false),
                    Instant::now() + Duration::from_secs(2)
                )
                .is_err()
            );
        }
    }
}

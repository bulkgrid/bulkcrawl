//! Async discovery and direct HTTP transport. In-flight requests and timers
//! are dropped together on cancellation.
use crate::http::{
    FetchTextOptions, FetchTextResult, Method, body_text, checked_url, decode_bytes,
    request_headers,
};
use anyhow::{Result, ensure};
use futures_util::{StreamExt, stream};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub fn drive<T>(cancel: &AtomicBool, work: impl Future<Output = T>) -> Result<T> {
    let run = async {
        tokio::select! {
            biased;
            _=async {while !cancel.load(Ordering::Relaxed) {tokio::time::sleep(Duration::from_millis(20)).await;}}=>anyhow::bail!("Discovery cancelled"),
            result=work=>Ok(result)
        }
    };
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        return handle.block_on(run);
    }
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(run)
}
pub async fn ordered<I, T>(jobs: Vec<I>, limit: usize, f: impl AsyncFn(I) -> T) -> Vec<T> {
    let f = &f;
    let mut rows = stream::iter(jobs.into_iter().enumerate())
        .map(|(i, job)| async move { (i, f(job).await) })
        .buffer_unordered(limit.max(1))
        .collect::<Vec<_>>()
        .await;
    rows.sort_unstable_by_key(|row| row.0);
    rows.into_iter().map(|(_, value)| value).collect()
}
fn builder() -> reqwest::ClientBuilder {
    if rustls::crypto::CryptoProvider::get_default().is_none() {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
}
pub fn client(policy: Option<crate::network::Policy>) -> Result<reqwest::Client> {
    let mut transport = builder();
    if let Some(policy) = policy {
        // Resolve once, at connect time, and hand only checked addresses to the socket.
        transport = transport.dns_resolver(std::sync::Arc::new(GuardedDns(policy)));
    }
    Ok(transport.build()?)
}

struct GuardedDns(crate::network::Policy);
impl reqwest::dns::Resolve for GuardedDns {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let policy = self.0;
        Box::pin(async move {
            let addresses: Vec<_> = tokio::net::lookup_host((name.as_str(), 0)).await?.collect();
            policy
                .check_addresses(&addresses)
                .map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
            Ok(Box::new(addresses.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

/// A single crawl's async HTTP client. The URL checks and the DNS policy
/// are fixed together, including for redirects and reused connections.
#[derive(Clone)]
pub struct DirectClient {
    client: reqwest::Client,
    options: std::sync::Arc<FetchTextOptions>,
}
impl DirectClient {
    pub fn new(crawl: &crate::contract::CrawlOptions, concurrency: usize) -> Result<Self> {
        ensure!(
            crawl.use_http
                && crawl.http_only
                && crawl.proxy.is_none()
                && crawl.request_rules.is_none()
                && !crawl.respect_robots_txt
                && crawl.crawl_delay_ms == 0
                && crawl.headers.is_empty()
                && crawl.location.is_none(),
            "Unsupported direct transport options"
        );
        let mut transport = builder()
            // Negotiate HTTP/2 over TLS and retain HTTP/1.1 on older origins.
            // Allow one full wave of completions to return to the pool.
            // A smaller fixed limit can exhaust ephemeral ports on fast sites.
            .pool_max_idle_per_host(concurrency)
            .pool_idle_timeout(Duration::from_secs(15))
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .user_agent(crawl.user_agent.as_deref().unwrap_or("Bulkcrawl/0.1"));
        if let Some(policy) = crawl.network_policy {
            transport = transport.dns_resolver(std::sync::Arc::new(GuardedDns(policy)));
        }
        let options = FetchTextOptions {
            download_policy: true,
            user_agent: None,
            ..FetchTextOptions::for_crawl(crawl)
        };
        Ok(Self {
            client: transport.build()?,
            options: std::sync::Arc::new(options),
        })
    }

    pub async fn get(&self, input: &str) -> Result<FetchTextResult<Vec<u8>>> {
        fetch_raw(&self.client, input, &self.options, &AtomicBool::new(false)).await
    }
}

pub async fn fetch(
    client: &reqwest::Client,
    input: &str,
    opts: &FetchTextOptions,
    cancelled: &AtomicBool,
) -> Result<FetchTextResult> {
    Ok(fetch_raw(client, input, opts, cancelled)
        .await?
        .map_body(|bytes| body_text(bytes, opts)))
}

// Feed the shared synchronous decompressor a bounded number of wire
// chunks. A large download never needs a second full compressed body in
// memory, and the download policy can end the request early.
async fn decode_stream(
    mut response: reqwest::Response,
    encoding: String,
    options: FetchTextOptions,
    deadline: Instant,
) -> Result<Vec<u8>> {
    struct Chunks {
        receiver: tokio::sync::mpsc::Receiver<bytes::Bytes>,
        current: std::io::Cursor<bytes::Bytes>,
    }
    impl std::io::Read for Chunks {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            while !buf.is_empty()
                && self.current.position() as usize == self.current.get_ref().len()
            {
                let Some(next) = self.receiver.blocking_recv() else {
                    return Ok(0);
                };
                self.current = std::io::Cursor::new(next);
            }
            self.current.read(buf)
        }
    }

    let (sender, receiver) = tokio::sync::mpsc::channel(2);
    let decode = tokio::task::spawn_blocking(move || {
        let chunks = Chunks {
            receiver,
            current: Default::default(),
        };
        decode_bytes(
            Box::new(chunks),
            &encoding,
            &options,
            &AtomicBool::new(false),
            deadline,
        )
    });
    loop {
        tokio::select! {
            _ = sender.closed() => break,
            chunk = response.chunk() => {
                let Some(chunk) = chunk? else {break};
                if sender.send(chunk).await.is_err() {break;}
            }
        }
    }
    drop(sender);
    decode.await?
}

async fn fetch_raw(
    client: &reqwest::Client,
    input: &str,
    opts: &FetchTextOptions,
    cancelled: &AtomicBool,
) -> Result<FetchTextResult<Vec<u8>>> {
    opts.validate()?;
    let budget = Duration::from_millis(opts.timeout_ms);
    let start = Instant::now();
    let deadline = start + budget;
    let mut url = checked_url(input, opts.public_only)?;
    let mut headers = request_headers(opts);
    ensure!(
        (!opts.public_only && opts.network_policy.is_none()) || opts.proxy.is_none(),
        "Public address validation cannot be combined with a proxy"
    );
    let mut client = std::borrow::Cow::Borrowed(client);
    if let Some(proxy) = &opts.proxy {
        let origin = url::Url::parse(&proxy.server)?;
        ensure!(
            origin.scheme() == "http"
                && origin.username().is_empty()
                && origin.password().is_none(),
            "Invalid proxy server URL"
        );
        let mut forward = reqwest::Proxy::all(origin)?;
        if proxy.username.is_some() || proxy.password.is_some() {
            let username = proxy.username.as_deref().unwrap_or_default();
            ensure!(
                !username.contains(':'),
                "Proxy username cannot contain a colon"
            );
            forward = forward.basic_auth(username, proxy.password.as_deref().unwrap_or_default());
        }
        client = std::borrow::Cow::Owned(builder().proxy(forward).build()?);
    }
    tokio::time::timeout(budget, async {
        for hop in 0..=20 {
            ensure!(!cancelled.load(Ordering::Relaxed), "Discovery cancelled");
            if let Some(policy) = opts.network_policy {
                policy.check_parsed(&url)?;
            }
            if opts.public_only
                && let Some(domain) = url.domain()
            {
                let addrs = tokio::net::lookup_host((domain, url.port_or_known_default().unwrap()))
                    .await?
                    .collect::<Vec<_>>();
                ensure!(
                    !addrs.is_empty()
                        && addrs.iter().all(|a| crate::public_http::public_ip(a.ip())),
                    "Cannot fetch non-public network addresses"
                );
                client =
                    std::borrow::Cow::Owned(builder().resolve_to_addrs(domain, &addrs).build()?);
            }
            let mut request = if opts.method == Method::Head {
                client.head(url.clone())
            } else {
                client.get(url.clone())
            };
            if !headers
                .keys()
                .any(|key| key.eq_ignore_ascii_case("accept-encoding"))
            {
                request = request.header("Accept-Encoding", "gzip, deflate");
            }
            for (key, value) in &headers {
                request = request.header(key, value);
            }
            let mut response = request.send().await?;
            let status = response.status().as_u16();
            if opts.follow_redirects
                && matches!(status, 301 | 302 | 303 | 307 | 308)
                && let Some(location) = response.headers().get("location")
            {
                ensure!(hop < 20, "Too many redirects");
                let next = checked_url(url.join(location.to_str()?)?.as_str(), opts.public_only)?;
                if url.origin() != next.origin() {
                    headers.retain(|name, _| {
                        !matches!(
                            name.to_ascii_lowercase().as_str(),
                            "authorization" | "proxy-authorization" | "cookie" | "host"
                        )
                    });
                }
                url = next;
                continue;
            }
            let headers = response
                .headers()
                .keys()
                .map(|key| {
                    let mut values = response
                        .headers()
                        .get_all(key)
                        .iter()
                        .filter_map(|v| v.to_str().ok());
                    let mut combined = values.next().unwrap_or("").to_owned();
                    for value in values {
                        combined.push_str(", ");
                        combined.push_str(value);
                    }
                    (key.to_string(), combined)
                })
                .collect::<BTreeMap<_, _>>();
            let encoding = headers
                .get("content-encoding")
                .map(|s| s.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let content = if opts.method == Method::Head
                || (opts.skip_zip_archives && crate::urls::is_zip_response(url.as_str(), &headers))
            {
                Vec::new()
            } else if opts.download_policy && !encoding.is_empty() && encoding != "identity" {
                let mut decode = opts.clone();
                if (200..300).contains(&status) {
                    decode.policy_context = Some((url.to_string(), headers.clone()));
                }
                decode_stream(response, encoding, decode, deadline).await?
            } else {
                // Bound the reservation even when the response advertises an
                // untrusted length. Grow normally above the allocation hint.
                let reserve = response
                    .content_length()
                    .unwrap_or(0)
                    .min(opts.max_response_bytes.unwrap_or(u64::MAX))
                    .min(if opts.head_only {
                        65536
                    } else {
                        2 * 1024 * 1024
                    });
                let mut bytes = Vec::with_capacity(reserve as usize);
                let mut check_download = opts.download_policy && (200..300).contains(&status);
                while let Some(chunk) = response.chunk().await? {
                    let previous = bytes.len();
                    bytes.extend_from_slice(&chunk);
                    if encoding.is_empty() || encoding == "identity" {
                        if check_download && bytes.len() >= 512 {
                            if crate::download::html(&bytes) {
                                check_download = false;
                            } else if crate::download::classify(
                                url.as_str(),
                                &headers,
                                &bytes,
                                false,
                            ) == crate::download::Decision::Skip
                            {
                                break;
                            }
                        }
                        if opts.head_only
                            && (bytes.len() >= 65536
                                || bytes[previous.saturating_sub(6)..]
                                    .windows(7)
                                    .any(|s| s.eq_ignore_ascii_case(b"</head>")))
                        {
                            break;
                        }
                        if let Some(limit) = opts.max_response_bytes {
                            ensure!(
                                bytes.len() as u64 <= limit,
                                "Response exceeds the {limit} byte limit"
                            );
                        }
                    }
                }
                if !opts.head_only
                    && !opts.decompress_gzip
                    && (encoding.is_empty() || encoding == "identity")
                {
                    bytes
                } else {
                    decode_bytes(
                        Box::new(std::io::Cursor::new(bytes)),
                        &encoding,
                        opts,
                        cancelled,
                        deadline,
                    )?
                }
            };
            return Ok(FetchTextResult {
                content,
                content_type: headers.get("content-type").cloned(),
                headers,
                status,
                final_url: (url.as_str() != input).then(|| url.to_string()),
                response_time_ms: start.elapsed().as_millis() as u64,
            });
        }
        unreachable!()
    })
    .await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };
    #[tokio::test]
    async fn direct_client_checks_hosts_addresses_and_every_redirect() {
        let mut options: crate::contract::CrawlOptions = serde_json::from_str(
            r#"{"networkPolicy":"public","httpOnly":true,"useHttp":true,"timeout":2000}"#,
        )
        .unwrap();
        let public = DirectClient::new(&options, 2).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let base = format!("http://{addr}");
        assert!(public.get(&base).await.is_err());
        assert!(
            public
                .get(&format!("http://localhost:{}", addr.port()))
                .await
                .is_err()
        );
        options.network_policy = Some(crate::network::Policy::Local);
        let local = DirectClient::new(&options, 2).unwrap();
        let server = std::thread::spawn(move || {
            for path in ["/blocked", "/gzip", "/final"] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0; 1024];
                let size = socket.read(&mut request).unwrap();
                assert!(
                    String::from_utf8_lossy(&request[..size]).starts_with(&format!("GET {path} "))
                );
                match path {
                    "/blocked" => socket.write_all(b"HTTP/1.1 302 Found\r\nConnection: close\r\nLocation: http://169.254.169.254/\r\n\r\n").unwrap(),
                    "/gzip" => socket.write_all(b"HTTP/1.1 302 Found\r\nConnection: close\r\nLocation: /final\r\n\r\n").unwrap(),
                    _ => {
                        socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Encoding: gzip\r\nX-Tag: a\r\nX-Tag: b\r\n\r\n").unwrap();
                        let mut gzip = flate2::write::GzEncoder::new(socket,Default::default());
                        gzip.write_all(b"<h1>Compressed</h1>").unwrap();
                        gzip.finish().unwrap();
                    }
                }
            }
        });
        let err = local.get(&format!("{base}/blocked")).await.unwrap_err();
        assert!(err.to_string().contains("restricted address"));
        let page = local.get(&format!("{base}/gzip")).await.unwrap();
        assert_eq!(page.content, b"<h1>Compressed</h1>");
        assert_eq!(page.headers["x-tag"], "a, b");
        assert_eq!(page.final_url, Some(format!("{base}/final")));
        server.join().unwrap();
        options.respect_robots_txt = true;
        assert!(DirectClient::new(&options, 2).is_err());
        options.respect_robots_txt = false;
        options.headers.insert("Cookie".into(), "value".into());
        assert!(DirectClient::new(&options, 2).is_err());
    }

    #[test]
    fn loopback_redirect_gzip_head_and_error_status() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            for path in ["/start", "/final", "/head", "/missing"] {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0; 1024];
                let size = socket.read(&mut request).unwrap();
                assert!(
                    String::from_utf8_lossy(&request[..size]).starts_with(&format!("GET {path} "))
                );
                match path {
                    "/start"=>socket.write_all(b"HTTP/1.1 302 Found\r\nConnection: close\r\nLocation: /final\r\n\r\n").unwrap(),
                    "/final"=>{
                        socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Encoding: gzip\r\n\r\n").unwrap();
                        let mut gzip=flate2::write::GzEncoder::new(socket,Default::default());
                        gzip.write_all(b"<urlset/>").unwrap();gzip.finish().unwrap();
                    }
                    "/head"=>socket.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 10000\r\n\r\n<head>title</head>ignored").unwrap(),
                    _=>socket.write_all(b"HTTP/1.1 404 Missing\r\nConnection: close\r\n\r\nmissing").unwrap(),
                }
            }
        });
        let jobs = ["start", "head", "missing"].map(|path| {
            (
                format!("{base}/{path}"),
                FetchTextOptions {
                    head_only: path == "head",
                    ..Default::default()
                },
            )
        });
        let results = crate::discovery_parallel::fetch(jobs.into(), 1, &AtomicBool::new(false));
        let first = results[0].as_ref().unwrap();
        assert_eq!(first.final_url.as_ref().unwrap(), &format!("{base}/final"));
        assert_eq!(first.content, "<urlset/>");
        assert_eq!(results[1].as_ref().unwrap().content, "<head>title</head>");
        assert_eq!(results[2].as_ref().unwrap().status, 404);
        server.join().unwrap();
    }
    #[test]
    fn public_discovery_checks_resolved_addresses_for_parallel_fetches() {
        use crate::network::Policy;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let url = format!(
            "http://localhost:{}/doc",
            listener.local_addr().unwrap().port()
        );
        let opts = FetchTextOptions {
            network_policy: Some(Policy::Public),
            timeout_ms: 1000,
            ..Default::default()
        };
        let cancelled = AtomicBool::new(false);
        for fetch in [
            crate::discovery_parallel::fetch,
            crate::discovery_parallel::fetch_heads,
        ] {
            let jobs = vec![(url.clone(), opts.clone())];
            assert!(fetch(jobs, 1, &cancelled)[0].is_err());
        }
        let checks = crate::seed::Options {
            network_policy: Some(Policy::Public),
            respect_robots: true,
            live_check: true,
            request_timeout_ms: 1000,
            ..Default::default()
        };
        let results = crate::seed_checks::run(vec![url], &checks, &cancelled).unwrap();
        assert_eq!(results[0]["status"], "not_valid");
        assert_eq!(
            listener.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
    }

    #[test]
    fn cancellation_interrupts_pending_work_and_public_guard_rejects_loopback() {
        let cancelled = AtomicBool::new(false);
        let err = drive(&cancelled, async {
            cancelled.store(true, Ordering::Relaxed);
            tokio::time::sleep(Duration::from_secs(2)).await;
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "Discovery cancelled");
        let jobs = vec![(
            "http://127.0.0.1/".into(),
            FetchTextOptions {
                public_only: true,
                ..Default::default()
            },
        )];
        let result = crate::discovery_parallel::fetch(jobs, 1, &AtomicBool::new(false));
        assert!(
            result[0]
                .as_ref()
                .unwrap_err()
                .to_string()
                .contains("non-public")
        );
    }
}

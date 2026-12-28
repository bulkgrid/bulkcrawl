//! Stateless JSON API. Only the operator can configure credentials and network access.
use crate::{
    engine::Engine,
    options::validate_url,
    requests::{Crawl, Map, Scrape},
};
use anyhow::{Context, Result, ensure};
use bulkcrawl_core::network::Policy;
use clap::Args;
use http_body_util::{BodyExt, Full, Limited};
use hyper::{
    Method, Request, Response, StatusCode,
    body::{Bytes, Incoming},
    header::{self, HeaderMap, HeaderValue},
    server::conn::http1,
    service::service_fn,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    convert::Infallible,
    net::SocketAddr,
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::{net::TcpListener, sync::Semaphore, task::JoinSet, time::timeout};
use tokio_util::sync::CancellationToken;

const MAX_BODY: usize = 64 * 1024;
const MAX_CONNECTIONS: usize = 64;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const SPEC: &str = include_str!("openapi.json");
type Reply = Response<Full<Bytes>>;

#[derive(Args)]
pub struct Settings {
    /// HTTP listener. Non-loopback listeners require BULKCRAWL_API_KEY.
    #[arg(long, default_value = "127.0.0.1:8080")]
    bind: SocketAddr,
    /// Allow local and private targets for scrape and crawl. Requires an API key.
    #[arg(long)]
    pub allow_private: bool,
    /// Simultaneous reads. A crawl runs exclusively with up to this many workers (cap 4).
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u32).range(1..=16))]
    max_concurrency: u32,
    /// Wall time budget for a complete operation, including multi-page crawls.
    #[arg(long, default_value_t = 180000, value_parser = clap::value_parser!(u64).range(1..=900000))]
    request_timeout_ms: u64,
}

fn key_hash(key: &[u8]) -> [u8; 32] {
    Sha256::digest(key).into()
}

fn key(settings: &Settings) -> Result<Option<[u8; 32]>> {
    match std::env::var("BULKCRAWL_API_KEY") {
        Ok(value) => {
            ensure!(
                !value.is_empty() && value.bytes().all(|c| c.is_ascii_graphic()),
                "BULKCRAWL_API_KEY must contain visible ASCII without spaces"
            );
            Ok(Some(key_hash(value.as_bytes())))
        }
        Err(std::env::VarError::NotPresent)
            if settings.bind.ip().is_loopback() && !settings.allow_private =>
        {
            Ok(None)
        }
        _ => anyhow::bail!(
            "Set BULKCRAWL_API_KEY before binding outside loopback or allowing private targets"
        ),
    }
}

fn authorized(headers: &HeaderMap, hash: Option<&[u8; 32]>) -> bool {
    let Some(hash) = hash else { return true };
    let mut keys = headers.get_all("x-api-key").iter();
    let mut auth = headers.get_all(header::AUTHORIZATION).iter();
    let candidate = match (keys.next(), auth.next()) {
        (Some(k), None) if keys.next().is_none() => k.as_bytes(),
        (None, Some(k)) if auth.next().is_none() => {
            let Some((scheme, value)) = k.to_str().ok().and_then(|v| v.split_once(' ')) else {
                return false;
            };
            if !scheme.eq_ignore_ascii_case("bearer") {
                return false;
            }
            value.as_bytes()
        }
        _ => return false,
    };
    hash.ct_eq(&key_hash(candidate)).into()
}

struct Server {
    engine: Engine,
    settings: Settings,
    key: Option<[u8; 32]>,
    permits: Semaphore,
    stop: CancellationToken,
    next_id: AtomicU64,
}

fn reply(status: StatusCode, bytes: impl Into<Bytes>) -> Reply {
    let mut response = Response::new(Full::new(bytes.into()));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );
    response
}

struct Failure(StatusCode, &'static str, &'static str);
impl Failure {
    fn response(self) -> Reply {
        let Self(status, code, message) = self;
        let mut response = reply(status, json!({"code":code,"error":message}).to_string());
        let headers = response.headers_mut();
        match status {
            StatusCode::UNAUTHORIZED => {
                headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
            }
            StatusCode::TOO_MANY_REQUESTS => {
                headers.insert(header::RETRY_AFTER, HeaderValue::from_static("1"));
            }
            _ => {}
        }
        response
    }
}
const BAD: Failure = Failure(
    StatusCode::BAD_REQUEST,
    "INVALID_REQUEST",
    "Check the URL, fields, option types and limits",
);
const DENIED: Failure = Failure(
    StatusCode::FORBIDDEN,
    "TARGET_BLOCKED",
    "Target denied by network policy",
);

fn decode<T: DeserializeOwned>(data: &[u8]) -> Result<T, Failure> {
    serde_json::from_slice(data).map_err(|_| BAD)
}

impl Server {
    async fn dispatch(&self, req: Request<Incoming>) -> Result<Reply, Failure> {
        let path = req.uri().path();
        if path == "/health" && req.method() == Method::GET {
            return Ok(reply(StatusCode::OK, r#"{"status":"ok"}"#));
        }
        if !authorized(req.headers(), self.key.as_ref()) {
            return Err(Failure(
                StatusCode::UNAUTHORIZED,
                "UNAUTHORIZED",
                "Missing or invalid API key",
            ));
        }
        // No ambient browser authentication or cross-origin control of local Chrome.
        if req.headers().contains_key(header::ORIGIN) {
            return Err(Failure(
                StatusCode::FORBIDDEN,
                "ORIGIN_DENIED",
                "Browser origins are disabled",
            ));
        }
        if path == "/openapi.json" && req.method() == Method::GET {
            return Ok(reply(StatusCode::OK, SPEC));
        }
        let count = match path {
            "/v1/crawl" => self.settings.max_concurrency,
            "/v1/scrape" | "/v1/map" => 1,
            _ => {
                return Err(Failure(
                    StatusCode::NOT_FOUND,
                    "NOT_FOUND",
                    "Unknown endpoint",
                ));
            }
        };
        if req.method() != Method::POST {
            let mut response = Failure(
                StatusCode::METHOD_NOT_ALLOWED,
                "METHOD_NOT_ALLOWED",
                "Use POST",
            )
            .response();
            response
                .headers_mut()
                .insert(header::ALLOW, HeaderValue::from_static("POST"));
            return Ok(response);
        }
        let is_json = req
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/json"));
        if !is_json || req.headers().contains_key(header::CONTENT_ENCODING) {
            return Err(Failure(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "UNSUPPORTED_MEDIA_TYPE",
                "Send uncompressed application/json",
            ));
        }
        let (parts, body) = req.into_parts();
        let data = timeout(IO_TIMEOUT, Limited::new(body, MAX_BODY).collect())
            .await
            .map_err(|_| {
                Failure(
                    StatusCode::REQUEST_TIMEOUT,
                    "BODY_TIMEOUT",
                    "Timed out reading JSON",
                )
            })?
            .map_err(|e| {
                if e.is::<http_body_util::LengthLimitError>() {
                    Failure(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "BODY_TOO_LARGE",
                        "JSON bodies are limited to 64 KiB",
                    )
                } else {
                    BAD
                }
            })?
            .to_bytes();
        let job = match parts.uri.path() {
            "/v1/scrape" => Job::Scrape(decode(&data)?),
            "/v1/crawl" => Job::Crawl(decode(&data)?),
            _ => Job::Map(decode(&data)?),
        };
        job.validate(&self.engine)?;
        let _slot = self.permits.try_acquire_many(count).map_err(|_| {
            Failure(
                StatusCode::TOO_MANY_REQUESTS,
                "BUSY",
                "All workers are busy",
            )
        })?;
        let ct = self.stop.child_token();
        let _cancel_on_disconnect = ct.clone().drop_guard();
        let rendered = !matches!(job, Job::Map(_));
        let work = job.run(&self.engine, &ct);
        tokio::pin!(work);
        let value = tokio::select! {
            biased;
            _ = self.stop.cancelled() => {
                let _ = work.await;
                return Err(Failure(StatusCode::SERVICE_UNAVAILABLE, "SHUTDOWN", "Server shutting down"));
            }
            result = &mut work => result.map_err(|_| {
                Failure(StatusCode::BAD_GATEWAY, "CRAWL_FAILED", "Could not complete the operation")
            })?,
            _ = tokio::time::sleep(Duration::from_millis(self.settings.request_timeout_ms)) => {
                ct.cancel();
                let _ = timeout(Duration::from_millis(500), work).await;
                return Err(Failure(StatusCode::GATEWAY_TIMEOUT, "DEADLINE_EXCEEDED", "Request deadline exceeded"));
            }
        };
        let bytes = serde_json::to_vec(&value).map_err(|_| {
            Failure(
                StatusCode::INTERNAL_SERVER_ERROR,
                "SERIALIZATION",
                "Cannot encode result",
            )
        })?;
        drop(value);
        if rendered {
            crate::engine::release_free_pages();
        }
        Ok(reply(StatusCode::OK, bytes))
    }
    async fn respond(&self, req: Request<Incoming>) -> Result<Reply, Infallible> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut response = self.dispatch(req).await.unwrap_or_else(Failure::response);
        response
            .headers_mut()
            .insert("x-request-id", HeaderValue::from(id));
        Ok(response)
    }
}

enum Job {
    Scrape(Scrape),
    Crawl(Crawl),
    Map(Map),
}
impl Job {
    fn validate(&self, engine: &Engine) -> Result<(), Failure> {
        let (url, options) = match self {
            Self::Scrape(p) => (&p.url, Some(&p.options)),
            Self::Crawl(p) if (1..=100).contains(&p.max_pages) && p.max_depth <= 10 => {
                (&p.url, Some(&p.options))
            }
            Self::Map(p) if (1..=5000).contains(&p.limit) => (&p.url, None),
            _ => return Err(BAD),
        };
        validate_url(url).map_err(|_| BAD)?;
        let policy = if let Some(opts) = options {
            let resolved = engine.options(opts).map_err(|_| BAD)?;
            if resolved.pacing_min_ms > resolved.pacing_max_ms {
                return Err(BAD);
            }
            resolved.network_policy.unwrap_or(Policy::Public)
        } else {
            // Discovery always uses the public-only sitemap transport.
            Policy::Public
        };
        policy.check_url(url).map_err(|_| DENIED)?;
        Ok(())
    }
    async fn run(self, engine: &Engine, ct: &CancellationToken) -> Result<Value> {
        match self {
            Self::Scrape(p) => engine.scrape(p.url, &p.options, ct).await,
            Self::Crawl(p) => {
                engine
                    .crawl(p.url, &p.options, p.max_pages, p.max_depth, ct)
                    .await
            }
            Self::Map(p) => engine.map(p.url, p.limit, p.search, ct).await,
        }
    }
}

pub async fn serve(mut engine: Engine, settings: Settings, stop: CancellationToken) -> Result<()> {
    let key = key(&settings)?;
    engine.crawl_concurrency = settings.max_concurrency.min(engine.crawl_concurrency);
    let listener = TcpListener::bind(settings.bind)
        .await
        .context("Cannot bind REST listener")?;
    let state = Arc::new(Server {
        permits: Semaphore::new(settings.max_concurrency as usize),
        engine,
        key,
        settings,
        stop: stop.clone(),
        next_id: AtomicU64::new(1),
    });
    let mut connections = JoinSet::new();
    eprintln!("Bulkcrawl listening on http://{}", listener.local_addr()?);
    loop {
        tokio::select! {
            biased;
            _ = stop.cancelled() => break,
            Some(_) = connections.join_next(), if !connections.is_empty() => {},
            result = listener.accept(), if connections.len() < MAX_CONNECTIONS => {
                let (stream, _) = result?;
                let server = state.clone();
                let cancel = stop.clone();
                connections.spawn(async move {
                    let service = service_fn(|req| server.respond(req));
                    let conn = http1::Builder::new()
                        .timer(TokioTimer::new())
                        .header_read_timeout(IO_TIMEOUT)
                        .max_buf_size(64 * 1024)
                        .serve_connection(TokioIo::new(stream), service);
                    tokio::pin!(conn);
                    tokio::select! {
                        _ = &mut conn => {},
                        _ = cancel.cancelled() => {
                            conn.as_mut().graceful_shutdown();
                            let _ = conn.await;
                        }
                    }
                });
            }
        }
    }
    drop(listener);
    if timeout(Duration::from_secs(8), async {
        while connections.join_next().await.is_some() {}
    })
    .await
    .is_err()
    {
        connections.shutdown().await;
    }
    state.engine.close().await;
    Ok(())
}

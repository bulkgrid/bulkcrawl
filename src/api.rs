//! REST and hosted clients. Requests use the selected server and never fall back to another service.
use reqwest::{Client, Method, Url, header::HeaderValue};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("invalid {0}")]
    Invalid(&'static str),
    #[error("API returned HTTP {status}")]
    Api {
        status: u16,
        request_id: Option<String>,
        retry_after: Option<String>,
        code: Option<String>,
    },
    #[error("request timed out")]
    Timeout,
    #[error("request failed")]
    Transport,
    #[error("invalid response from API")]
    Response,
    #[error("polling expired; resume with the same run ID")]
    WaitTimeout,
    #[error("cloud run {id} ended with status {status}")]
    RunFailed { id: String, status: String },
    #[error("cloud polling expired for run {0}; the run may still be active")]
    RunTimeout(String),
    #[cfg(feature = "native")]
    #[error(transparent)]
    Native(#[from] anyhow::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Deserialize)]
pub struct Run {
    pub id: String,
    pub status: String,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}
impl Run {
    pub fn finished(&self) -> bool {
        matches!(self.status.as_str(), "completed" | "failed" | "cancelled")
    }
}

#[derive(Debug, Deserialize)]
pub struct Results {
    pub results: Vec<Value>,
    pub page: u64,
    pub limit: u64,
    pub total: u64,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

#[derive(Debug, Deserialize)]
pub struct Page {
    pub url: String,
    pub success: bool,
    pub data: Option<Value>,
    pub error: Option<Value>,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrawlResult {
    pub success: bool,
    pub pages: Vec<Page>,
    pub max_depth: u32,
    pub max_pages: usize,
}
#[derive(Debug, Deserialize)]
pub struct MapResult {
    pub success: bool,
    pub links: Vec<Link>,
    #[serde(default)]
    pub warnings: Vec<String>,
}
#[derive(Debug, Deserialize)]
pub struct Link {
    pub url: String,
}

#[derive(Debug, Default, Serialize)]
pub struct CrawlInput {
    pub urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
}
#[derive(Debug, Default, Serialize)]
pub struct DeepCrawlInput {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<Value>,
}
#[derive(Debug, Default, Serialize)]
pub struct MapInput {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<Value>,
}
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractInput {
    pub urls: Vec<String>,
    pub query: String,
    pub schema: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_retries: Option<u32>,
}

#[derive(Clone)]
struct Transport {
    http: Client,
    origin: Url,
    key: Option<HeaderValue>,
}

fn segment(s: &str) -> Result<&str> {
    if matches!(s, "" | "." | "..") {
        return Err(Error::Invalid("resource ID"));
    }
    Ok(s)
}
fn network_error(e: reqwest::Error) -> Error {
    if e.is_timeout() {
        Error::Timeout
    } else {
        Error::Transport
    }
}
impl Transport {
    fn new(base_url: &str, api_key: Option<&str>, timeout: Duration) -> Result<Self> {
        let origin = Url::parse(base_url).map_err(|_| Error::Invalid("base URL"))?;
        let local = matches!(origin.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        if (origin.scheme() != "https" && !(origin.scheme() == "http" && local))
            || !origin.username().is_empty()
            || origin.password().is_some()
            || origin.path() != "/"
            || origin.query().is_some()
            || origin.fragment().is_some()
        {
            return Err(Error::Invalid("base URL"));
        }
        if timeout.is_zero() {
            return Err(Error::Invalid("timeout"));
        }
        let mut key = None;
        if let Some(api_key) = api_key {
            if api_key.is_empty() || !api_key.bytes().all(|c| c.is_ascii_graphic()) {
                return Err(Error::Invalid("API key"));
            }
            let mut k = HeaderValue::from_str(api_key).map_err(|_| Error::Invalid("API key"))?;
            k.set_sensitive(true);
            key = Some(k);
        }
        if rustls::crypto::CryptoProvider::get_default().is_none() {
            let _ = rustls::crypto::ring::default_provider().install_default();
        }
        let http = Client::builder()
            .user_agent(concat!("bulkcrawl-rust/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none())
            .timeout(timeout)
            .retry(reqwest::retry::never())
            .build()
            .map_err(network_error)?;
        Ok(Self { http, origin, key })
    }

    async fn request(
        &self,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<reqwest::Response> {
        let mut url = self.origin.clone();
        url.path_segments_mut()
            .map_err(|_| Error::Invalid("base URL"))?
            .extend(path);
        if !query.is_empty() {
            url.query_pairs_mut().extend_pairs(query);
        }
        let mut req = self.http.request(method, url);
        if let Some(key) = &self.key {
            req = req.header("x-api-key", key.clone())
        }
        if let Some(body) = body {
            req = req.json(&body)
        }
        let response = req.send().await.map_err(network_error)?;
        if !response.status().is_success() {
            let header = |h: &str| response.headers().get(h)?.to_str().ok().map(str::to_owned);
            let request_id = header("x-request-id");
            let retry_after = header("retry-after");
            let status = response.status().as_u16();
            let code = response
                .json::<Value>()
                .await
                .ok()
                .and_then(|v| v.get("code")?.as_str().map(str::to_owned));
            return Err(Error::Api {
                status,
                request_id,
                retry_after,
                code,
            });
        }
        Ok(response)
    }

    async fn json<T: DeserializeOwned>(
        &self,
        method: Method,
        path: &[&str],
        query: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<T> {
        self.request(method, path, query, body)
            .await?
            .json()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    Error::Timeout
                } else {
                    Error::Response
                }
            })
    }
}

/// Hosted Bulkgrid runs. Submission never automatically retries a write.
#[derive(Clone)]
pub struct BulkcrawlCloud(Transport);
impl BulkcrawlCloud {
    pub fn new(api_key: &str) -> Result<Self> {
        Self::with_options("https://bulkgrid.com", api_key, Duration::from_secs(60))
    }
    pub fn from_env() -> Result<Self> {
        Self::new(
            &std::env::var("BULKGRID_API_KEY").map_err(|_| Error::Invalid("BULKGRID_API_KEY"))?,
        )
    }
    pub fn with_options(base_url: &str, api_key: &str, timeout: Duration) -> Result<Self> {
        Ok(Self(Transport::new(base_url, Some(api_key), timeout)?))
    }
    async fn submit(&self, route: &str, kind: &str, input: impl Serialize) -> Result<Run> {
        let mut data = serde_json::to_value(input).map_err(|_| Error::Invalid("input"))?;
        data["type"] = json!(kind);
        self.0
            .json(Method::POST, &["api", "v1", route], &[], Some(data))
            .await
    }
    pub async fn crawl(&self, input: CrawlInput) -> Result<Run> {
        self.submit("crawl", "crawl", input).await
    }
    pub async fn deep_crawl(&self, input: DeepCrawlInput) -> Result<Run> {
        self.submit("deep-crawl", "deep_crawl", input).await
    }
    pub async fn map(&self, input: MapInput) -> Result<Run> {
        self.submit("map", "map", input).await
    }
    pub async fn extract(&self, input: ExtractInput) -> Result<Run> {
        self.submit("extract", "extract", input).await
    }
    pub async fn get_run(&self, id: &str) -> Result<Run> {
        self.0
            .json(Method::GET, &["api", "v1", "runs", segment(id)?], &[], None)
            .await
    }
    pub async fn cancel_run(&self, id: &str) -> Result<bool> {
        #[derive(Deserialize)]
        struct Cancel {
            success: bool,
        }
        let v: Cancel = self
            .0
            .json(
                Method::POST,
                &["api", "v1", "runs", segment(id)?, "cancel"],
                &[],
                None,
            )
            .await?;
        Ok(v.success)
    }
    pub async fn list_results(&self, id: &str, page: u32, limit: u32) -> Result<Results> {
        if page == 0 || limit == 0 {
            return Err(Error::Invalid("pagination"));
        }
        self.0
            .json(
                Method::GET,
                &["api", "v1", "runs", segment(id)?, "results"],
                &[("page", &page.to_string()), ("limit", &limit.to_string())],
                None,
            )
            .await
    }
    pub async fn get_result_content(
        &self,
        id: &str,
        result_id: &str,
        format: &str,
    ) -> Result<String> {
        self.0
            .request(
                Method::GET,
                &[
                    "api",
                    "v1",
                    "runs",
                    segment(id)?,
                    "results",
                    segment(result_id)?,
                    "content",
                ],
                &[("type", format)],
                None,
            )
            .await?
            .text()
            .await
            .map_err(network_error)
    }
    /// Return the terminal run, including failed and cancelled states. Expiry leaves it running.
    pub async fn wait_for_run(
        &self,
        id: &str,
        timeout: Duration,
        interval: Duration,
    ) -> Result<Run> {
        if interval.is_zero() || timeout.is_zero() {
            return Err(Error::Invalid("polling duration"));
        }
        tokio::time::timeout(timeout, async {
            loop {
                let run = self.get_run(id).await?;
                if run.finished() {
                    return Ok(run);
                }
                tokio::time::sleep(interval).await;
            }
        })
        .await
        .map_err(|_| Error::WaitTimeout)?
    }
}

/// Direct, synchronous-result operations on a self-hosted server.
#[derive(Clone)]
pub struct SelfHosted(Transport);
impl SelfHosted {
    pub fn new(base_url: &str, api_key: Option<&str>) -> Result<Self> {
        Self::with_options(base_url, api_key, Duration::from_secs(190))
    }
    pub fn with_options(base_url: &str, api_key: Option<&str>, timeout: Duration) -> Result<Self> {
        Ok(Self(Transport::new(base_url, api_key, timeout)?))
    }
    pub async fn health(&self) -> Result<Value> {
        self.0.json(Method::GET, &["health"], &[], None).await
    }
    pub async fn scrape(&self, url: &str, options: Value) -> Result<Page> {
        self.0
            .json(
                Method::POST,
                &["v1", "scrape"],
                &[],
                Some(json!({"url":url,"options":options})),
            )
            .await
    }
    pub async fn crawl(
        &self,
        url: &str,
        max_pages: usize,
        max_depth: u32,
        options: Value,
    ) -> Result<CrawlResult> {
        self.0
            .json(
                Method::POST,
                &["v1", "crawl"],
                &[],
                Some(
                    json!({"url":url,"options":options,"maxPages":max_pages,"maxDepth":max_depth}),
                ),
            )
            .await
    }
    pub async fn map(&self, url: &str, limit: usize, search: Option<&str>) -> Result<MapResult> {
        self.0
            .json(
                Method::POST,
                &["v1", "map"],
                &[],
                Some(json!({"url":url,"limit":limit,"search":search})),
            )
            .await
    }
}

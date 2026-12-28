use napi_derive::napi;

#[napi]
pub fn is_browser_challenge(input: String) -> napi::Result<bool> {
    let block: Option<bulkcrawl::access::AccessBlock> =
        serde_json::from_str(&input).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(bulkcrawl::access::is_browser_challenge(block.as_ref()))
}

#[napi]
pub async fn crawl_url_json(url: String, options: String) -> napi::Result<String> {
    bulkcrawl::crawl_url_json(url, options)
        .await
        .map_err(|error| napi::Error::from_reason(error.to_string()))
}

use bulkcrawl::discovery::{MapCancellation, map_json};
use bulkcrawl::urls;
use std::sync::Arc;

#[napi]
pub struct FetchRequest {
    cancellation: Arc<bulkcrawl::http::FetchCancellation>,
}

#[napi]
impl FetchRequest {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            cancellation: Arc::default(),
        }
    }

    #[napi]
    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    #[napi]
    pub async fn run(&self, url: String, options: String) -> napi::Result<String> {
        bulkcrawl::http::fetch_text_json(url, options, self.cancellation.clone())
            .await
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }
}

#[napi]
pub struct MapRequest {
    cancellation: Arc<MapCancellation>,
}

#[napi]
impl MapRequest {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            cancellation: Arc::default(),
        }
    }

    #[napi]
    pub fn cancel(&self) {
        self.cancellation.cancel();
    }

    #[napi]
    pub async fn run(&self, url: String, options: String) -> napi::Result<String> {
        map_json(url, options, self.cancellation.clone())
            .await
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }
}

#[napi]
pub fn normalize_url(input: String, options: String) -> napi::Result<Option<String>> {
    let opts =
        serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(urls::normalize_url(&input, &opts))
}

#[napi]
pub fn normalize_identity_url(input: String, base: Option<String>) -> Option<String> {
    urls::normalize_identity_url(&input, base.as_deref())
}

#[napi]
pub fn get_queryless_url(input: String) -> Option<String> {
    urls::get_queryless_url(&input)
}

#[napi]
pub fn is_crawlable_content_url(input: String, base: Option<String>) -> bool {
    urls::is_crawlable_content_url(&input, base.as_deref())
}

#[napi]
pub fn generate_content_hash(content: String) -> String {
    urls::generate_content_hash(&content)
}

#[napi]
pub fn matches_url_path_filters(
    input: String,
    includes: Option<Vec<String>>,
    excludes: Option<Vec<String>>,
) -> bool {
    urls::matches_url_path_filters(
        &input,
        includes.as_deref().unwrap_or_default(),
        excludes.as_deref().unwrap_or_default(),
    )
}

#[napi]
pub fn is_url_within_crawl_scope(options: String) -> napi::Result<bool> {
    let opts =
        serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(urls::is_url_within_crawl_scope(&opts))
}

#[napi]
pub struct NativeBatch {
    inner: bulkcrawl::batch::CrawlBatch,
}

#[napi]
impl NativeBatch {
    #[napi]
    pub async fn next_json(&self) -> napi::Result<Option<String>> {
        self.inner
            .next_json()
            .await
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }

    #[napi]
    pub fn cancel(&self) {
        self.inner.cancel();
    }

    #[napi]
    pub async fn close(&self) -> napi::Result<()> {
        self.inner
            .close()
            .await
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }
}

#[napi]
pub async fn start_batch(
    urls: Vec<String>,
    options: String,
    concurrency: u32,
) -> napi::Result<NativeBatch> {
    let opts =
        serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    let inner = bulkcrawl::batch::CrawlBatch::start(urls, opts, concurrency as usize)
        .map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(NativeBatch { inner })
}

#[napi]
pub fn summarize_paths_json(urls: Vec<String>, options: String) -> napi::Result<String> {
    bulkcrawl::discovery::summarize_paths_json(urls, &options)
        .map_err(|e| napi::Error::from_reason(e.to_string()))
}

#[napi]
pub async fn start_deep(root: String, options: String) -> napi::Result<NativeBatch> {
    let options =
        serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    let inner = bulkcrawl::batch::CrawlBatch::start_deep(root, options)
        .map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(NativeBatch { inner })
}

#[napi]
pub struct HookSession {
    inner: Arc<bulkcrawl::hooks::HookSession>,
}
#[napi]
impl HookSession {
    #[napi(constructor)]
    pub fn new(names: Vec<String>) -> napi::Result<Self> {
        Ok(Self {
            inner: bulkcrawl::hooks::HookSession::new(names)
                .map_err(|e| napi::Error::from_reason(e.to_string()))?,
        })
    }
    #[napi]
    pub async fn next_json(&self) -> napi::Result<Option<String>> {
        self.inner
            .next_json()
            .await
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }
    #[napi]
    pub async fn command(&self, id: String, input: String) -> napi::Result<String> {
        self.inner
            .command(&id, &input)
            .await
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }
    #[napi]
    pub fn complete(&self, id: String, payload: String) -> napi::Result<()> {
        self.inner
            .complete(&id, &payload)
            .map_err(|e| napi::Error::from_reason(e.to_string()))
    }
    #[napi]
    pub fn close(&self) {
        self.inner.close();
    }
    #[napi]
    pub async fn start_batch(
        &self,
        urls: Vec<String>,
        options: String,
        concurrency: u32,
    ) -> napi::Result<NativeBatch> {
        let opts =
            serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
        let inner = bulkcrawl::batch::CrawlBatch::start_hooked(
            urls,
            opts,
            concurrency as usize,
            Some(self.inner.clone()),
        )
        .map_err(|e| napi::Error::from_reason(e.to_string()))?;
        Ok(NativeBatch { inner })
    }
    #[napi]
    pub async fn start_smart(&self, root: String, options: String) -> napi::Result<NativeBatch> {
        let opts =
            serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
        let inner = bulkcrawl::batch::CrawlBatch::start_smart(root, opts, Some(self.inner.clone()))
            .map_err(|e| napi::Error::from_reason(e.to_string()))?;
        Ok(NativeBatch { inner })
    }
    #[napi]
    pub async fn start_deep(&self, root: String, options: String) -> napi::Result<NativeBatch> {
        let opts =
            serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
        let inner = bulkcrawl::batch::CrawlBatch::start_deep_hooked(root, opts, self.inner.clone())
            .map_err(|e| napi::Error::from_reason(e.to_string()))?;
        Ok(NativeBatch { inner })
    }
}

#[napi]
pub async fn seed_search_json(query: String, options: String) -> napi::Result<String> {
    bulkcrawl::discovery::seed_search_json(query, options)
        .await
        .map_err(|e| napi::Error::from_reason(e.to_string()))
}

#[napi]
pub fn load_config_json(input: String) -> napi::Result<String> {
    bulkcrawl::config::load_json(&input).map_err(|e| napi::Error::from_reason(format!("{e:#}")))
}
#[napi]
pub fn config_options_json(config: String, options: String) -> napi::Result<String> {
    bulkcrawl::config::defaults_json(&config, &options)
        .map_err(|e| napi::Error::from_reason(e.to_string()))
}

#[napi]
pub async fn seed_domain_json(domain: String, options: String) -> napi::Result<String> {
    bulkcrawl::discovery::seed_domain_json(domain, options)
        .await
        .map_err(|e| napi::Error::from_reason(e.to_string()))
}

#[napi]
pub struct ClientState {
    state: bulkcrawl::client::State,
}
#[napi]
impl ClientState {
    #[napi]
    pub async fn close_idle(&self) {
        bulkcrawl::client::close_idle(self.state.id).await;
    }
    #[napi(constructor)]
    pub fn new() -> Self {
        Self {
            state: Default::default(),
        }
    }
    #[napi(getter)]
    pub fn id(&self) -> f64 {
        self.state.id as f64
    }
}

#[napi]
pub async fn start_smart(root: String, options: String) -> napi::Result<NativeBatch> {
    let opts =
        serde_json::from_str(&options).map_err(|e| napi::Error::from_reason(e.to_string()))?;
    let inner = bulkcrawl::batch::CrawlBatch::start_smart(root, opts, None)
        .map_err(|e| napi::Error::from_reason(e.to_string()))?;
    Ok(NativeBatch { inner })
}

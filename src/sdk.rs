//! Page-oriented operations shared by the native engine, REST and Bulkgrid Cloud.
use crate::api::{
    BulkcrawlCloud, CrawlInput, CrawlResult, DeepCrawlInput, Error, MapInput, MapResult, Page,
    Result, Run, SelfHosted,
};
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone)]
enum Backend {
    #[cfg(feature = "native")]
    Native(Option<crate::NetworkPolicy>),
    Server(SelfHosted),
    Cloud(BulkcrawlCloud),
}

/// Returns completed pages in all modes. Cloud requests can consume credits.
#[derive(Clone)]
pub struct BulkCrawl {
    backend: Backend,
    formats: Vec<String>,
}

#[cfg(feature = "native")]
impl Default for BulkCrawl {
    fn default() -> Self {
        Self::new()
    }
}

impl From<BulkcrawlCloud> for BulkCrawl {
    fn from(cloud: BulkcrawlCloud) -> Self {
        Self::using(Backend::Cloud(cloud))
    }
}

impl From<SelfHosted> for BulkCrawl {
    fn from(server: SelfHosted) -> Self {
        Self::using(Backend::Server(server))
    }
}

impl BulkCrawl {
    fn using(backend: Backend) -> Self {
        Self {
            backend,
            formats: vec!["markdown".into()],
        }
    }

    /// Run locally without a service or API key.
    #[cfg(feature = "native")]
    pub fn new() -> Self {
        Self::using(Backend::Native(None))
    }

    /// Select a network policy for local crawling, including link discovery.
    #[cfg(feature = "native")]
    pub fn native(policy: crate::NetworkPolicy) -> Self {
        Self::using(Backend::Native(Some(policy)))
    }

    /// Use a self-hosted server and its optional server key.
    pub fn self_hosted(api_url: &str, api_key: Option<&str>) -> Result<Self> {
        Ok(SelfHosted::new(api_url, api_key)?.into())
    }

    /// Run hosted jobs with a Bulkgrid API key.
    pub fn cloud(api_key: &str) -> Result<Self> {
        Ok(BulkcrawlCloud::new(api_key)?.into())
    }

    /// Select content formats for scrape and crawl. The default is Markdown.
    pub fn with_formats(mut self, formats: &[&str]) -> Result<Self> {
        if formats.is_empty()
            || formats
                .iter()
                .any(|f| !matches!(*f, "markdown" | "text" | "rawHtml" | "cleanHtml" | "links"))
        {
            return Err(Error::Invalid("output formats"));
        }
        self.formats = formats.iter().map(|f| f.to_string()).collect();
        Ok(self)
    }

    /// Fetch one URL and wait for its content.
    pub async fn scrape(&self, url: &str) -> Result<Page> {
        let options = json!({"formats": self.formats});
        match &self.backend {
            #[cfg(feature = "native")]
            Backend::Native(policy) => {
                let mut options = options;
                options["networkPolicy"] = json!(policy);
                let opts =
                    serde_json::from_value(options).map_err(|_| Error::Invalid("options"))?;
                native_page(crate::crawl_url(url, &opts).await?)
            }
            Backend::Server(server) => server.scrape(url, options).await,
            Backend::Cloud(cloud) => {
                let run = cloud
                    .crawl(CrawlInput {
                        urls: vec![url.into()],
                        options: Some(options),
                        ..Default::default()
                    })
                    .await?;
                self.pages(cloud, run, 1)
                    .await?
                    .pop()
                    .ok_or(Error::Response)
            }
        }
    }

    /// Follow links under the start path and return up to max_pages results.
    pub async fn crawl(&self, url: &str, max_pages: usize, max_depth: u32) -> Result<CrawlResult> {
        if max_pages == 0 {
            return Err(Error::Invalid("max_pages"));
        }
        let options = json!({"formats": self.formats});
        let config =
            json!({"maxDepth": max_depth, "maxPages": max_pages, "restrictToStartPath": true});
        let pages = match &self.backend {
            #[cfg(feature = "native")]
            Backend::Native(policy) => {
                let mut options = options;
                options["networkPolicy"] = json!(policy);
                let mut deep = config;
                deep["crawlOptions"] = options;
                deep["crawlOptions"]["respectRobotsTxt"] = json!(true);
                let opts =
                    serde_json::from_value(deep).map_err(|_| Error::Invalid("crawl options"))?;
                let batch = crate::batch::CrawlBatch::start_deep(url.into(), opts)?;
                let results: Result<Vec<Page>> = async {
                    let mut pages = Vec::new();
                    while pages.len() < max_pages {
                        let Some(page) = batch.next_result().await? else {
                            break;
                        };
                        pages.push(native_page(page)?);
                    }
                    Ok(pages)
                }
                .await;
                let cleanup = batch.close().await;
                let pages = results?;
                cleanup?;
                pages
            }
            Backend::Server(server) => {
                return server.crawl(url, max_pages, max_depth, options).await;
            }
            Backend::Cloud(_) if max_depth == 0 => vec![self.scrape(url).await?],
            Backend::Cloud(cloud) => {
                let run = cloud
                    .deep_crawl(DeepCrawlInput {
                        url: url.into(),
                        config: Some(config),
                        options: Some(options),
                    })
                    .await?;
                self.pages(cloud, run, max_pages).await?
            }
        };
        Ok(CrawlResult {
            success: !pages.is_empty() && pages.iter().all(|p| p.success),
            pages,
            max_depth,
            max_pages,
        })
    }

    /// Discover links, optionally filtering the URLs by a search string.
    pub async fn map(&self, url: &str, limit: usize, search: Option<&str>) -> Result<MapResult> {
        if limit == 0 {
            return Err(Error::Invalid("limit"));
        }
        let mut config = json!({"limit": limit});
        if let Some(search) = search {
            config["search"] = json!(search);
        }
        match &self.backend {
            #[cfg(feature = "native")]
            Backend::Native(_) => {
                let result =
                    crate::discovery::map_json(url.into(), config.to_string(), Default::default())
                        .await?;
                serde_json::from_str(&result).map_err(|_| Error::Response)
            }
            Backend::Server(server) => server.map(url, limit, search).await,
            Backend::Cloud(cloud) => {
                let run = cloud
                    .map(MapInput {
                        url: url.into(),
                        config: Some(config),
                    })
                    .await?;
                let mut done = finish(cloud, run).await?;
                let result = done.fields.remove("result_data").ok_or(Error::Response)?;
                serde_json::from_value(result).map_err(|_| Error::Response)
            }
        }
    }

    async fn pages(&self, cloud: &BulkcrawlCloud, run: Run, max_pages: usize) -> Result<Vec<Page>> {
        let run = finish(cloud, run).await?;
        let mut pages = Vec::new();
        for index in 1..=u32::MAX {
            let batch = cloud.list_results(&run.id, index, 50).await?;
            if batch.results.is_empty() && batch.total > pages.len() as u64 {
                return Err(Error::Response);
            }
            for mut row in batch.results {
                let url = row["url"].as_str().ok_or(Error::Response)?.to_owned();
                let id = row["id"].as_str().ok_or(Error::Response)?.to_owned();
                let status = row["status_code"].as_u64();
                let message = row["error_message"].as_str().filter(|s| !s.is_empty());
                let page = if message.is_some() || status.is_some_and(|s| s >= 400) {
                    let message = message
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("HTTP {}", status.unwrap_or_default()));
                    let error =
                        json!({"code": "CRAWL_ERROR", "message": message, "statusCode": status});
                    Page {
                        url,
                        success: false,
                        data: None,
                        error: Some(error),
                    }
                } else {
                    let mut data = json!({"status": status, "redirectedUrl": row["final_url"].as_str().unwrap_or(&url)});
                    data["metadata"] = row["metadata"].take();
                    for format in &self.formats {
                        if format == "links" {
                            data["links"] = if row["links"].is_array() {
                                row["links"].take()
                            } else {
                                json!([])
                            };
                        } else {
                            let content = cloud.get_result_content(&run.id, &id, format).await?;
                            data[format] = json!({"wordCount": content.split_whitespace().count(),
                                "contentLength": content.encode_utf16().count()});
                            data[format]["content"] = Value::String(content);
                        }
                    }
                    Page {
                        url,
                        success: true,
                        data: Some(data),
                        error: None,
                    }
                };
                pages.push(page);
                if pages.len() == max_pages {
                    return Ok(pages);
                }
            }
            if pages.len() as u64 >= batch.total {
                break;
            }
        }
        Ok(pages)
    }
}

async fn finish(cloud: &BulkcrawlCloud, run: Run) -> Result<Run> {
    let done = match cloud
        .wait_for_run(&run.id, Duration::from_secs(120), Duration::from_secs(1))
        .await
    {
        Err(Error::WaitTimeout) => return Err(Error::RunTimeout(run.id)),
        result => result?,
    };
    if done.status != "completed" {
        return Err(Error::RunFailed {
            id: run.id,
            status: done.status,
        });
    }
    Ok(done)
}

#[cfg(feature = "native")]
fn native_page(page: crate::CrawlResult) -> Result<Page> {
    // Serialization applies any output overrides from the native engine.
    serde_json::to_value(page)
        .and_then(serde_json::from_value)
        .map_err(|_| Error::Response)
}

impl Page {
    /// Markdown output, when requested and available.
    pub fn markdown(&self) -> Option<&str> {
        self.data
            .as_ref()?
            .get("markdown")?
            .get("content")?
            .as_str()
    }
}

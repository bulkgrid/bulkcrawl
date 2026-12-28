use crate::options::{PageOptions, validate_url};
use anyhow::{Result, ensure};
use bulkcrawl::{CrawlOptions, batch::CrawlBatch};
use serde_json::{Value, json};
use std::{path::Path, sync::Arc};
use tokio_util::sync::CancellationToken;

pub struct Engine {
    client: bulkcrawl::client::State,
    config: String,
    #[cfg(feature = "mcp")]
    pub read_only_crawls: bool,
    pub public_only: bool,
    pub crawl_concurrency: u32,
}

impl Engine {
    pub fn new(path: Option<&Path>) -> Result<Self> {
        let input = path.map(|p| json!(p)).unwrap_or_else(|| json!({}));
        let config = bulkcrawl::config::load_json(&input.to_string())?;
        // Validate configured defaults at startup even in builds without MCP.
        let _defaults: CrawlOptions =
            serde_json::from_str(&bulkcrawl::config::defaults_json(&config, "{}")?)?;
        Ok(Self {
            client: Default::default(),
            config,
            #[cfg(feature = "mcp")]
            read_only_crawls: _defaults.actions.is_empty()
                && !_defaults.use_interactions
                && !_defaults.remove_consent_popups,
            public_only: false,
            crawl_concurrency: 4,
        })
    }

    pub fn options(&self, options: &PageOptions) -> Result<CrawlOptions> {
        let mut value = options.value()?;
        // Partial locale overrides preserve the other configured locale fields.
        let defaults: Value =
            serde_json::from_str(&bulkcrawl::config::defaults_json(&self.config, "{}")?)?;
        if let (Some(location), Some(prior)) = (
            value.get_mut("location").and_then(Value::as_object_mut),
            defaults.get("location").and_then(Value::as_object),
        ) {
            for (key, val) in prior {
                location.entry(key.clone()).or_insert_with(|| val.clone());
            }
        }
        let merged = bulkcrawl::config::defaults_json(&self.config, &value.to_string())?;
        let mut options: CrawlOptions = serde_json::from_str(&merged)?;
        options.client_id = Some(self.client.id);
        options.network_policy = Some(if self.public_only {
            bulkcrawl_core::network::Policy::Public
        } else {
            options
                .network_policy
                .unwrap_or(bulkcrawl_core::network::Policy::Local)
        });
        ensure!(
            options.timeout > 0 && options.timeout <= 150_000,
            "timeout must be between 1 and 150000 ms"
        );
        Ok(options)
    }

    pub async fn scrape(
        &self,
        url: String,
        options: &PageOptions,
        ct: &CancellationToken,
    ) -> Result<Value> {
        self.scrape_with_options(url, self.options(options)?, ct)
            .await
    }

    pub async fn scrape_with_options(
        &self,
        url: String,
        options: CrawlOptions,
        ct: &CancellationToken,
    ) -> Result<Value> {
        validate_url(&url)?;
        let batch = CrawlBatch::start(vec![url], options, 1)?;
        let mut pages = collect(batch, 1, ct).await?;
        pages
            .pop()
            .ok_or_else(|| anyhow::anyhow!("Crawl returned no page"))
    }

    pub async fn crawl(
        &self,
        url: String,
        options: &PageOptions,
        max_pages: usize,
        max_depth: u32,
        ct: &CancellationToken,
    ) -> Result<Value> {
        validate_url(&url)?;
        ensure!(
            (1..=100).contains(&max_pages),
            "maxPages must be between 1 and 100"
        );
        ensure!(max_depth <= 10, "maxDepth must be at most 10");
        let mut opts = self.options(options)?;
        let configured: Value =
            serde_json::from_str(&bulkcrawl::config::defaults_json(&self.config, "{}")?)?;
        if options.respect_robots_txt.is_none() && configured.get("respectRobotsTxt").is_none() {
            opts.respect_robots_txt = true;
        }
        let mut crawl = serde_json::to_value(&opts)?;
        crawl["__clientId"] = json!(self.client.id);
        if let Some(memory) = &opts.memory {
            crawl["__memory"] = memory.clone();
        }
        crawl["concurrency"] = json!(self.crawl_concurrency);
        let deep = serde_json::from_value(
            json!({"maxDepth":max_depth,"maxPages":max_pages,"restrictToStartPath":true,"crawlOptions":crawl}),
        )?;
        // Bound returned failures too: the engine's maxPages counts successes.
        let pages = collect(CrawlBatch::start_deep(url, deep)?, max_pages, ct).await?;
        let success = !pages.is_empty() && pages.iter().all(|v| v["success"] == true);
        Ok(json!({"success":success,"pages":pages,"maxPages":max_pages,"maxDepth":max_depth}))
    }

    pub async fn map(
        &self,
        url: String,
        limit: usize,
        search: Option<String>,
        ct: &CancellationToken,
    ) -> Result<Value> {
        validate_url(&url)?;
        ensure!(
            (1..=5000).contains(&limit),
            "limit must be between 1 and 5000"
        );
        let cancel = Arc::new(bulkcrawl::discovery::MapCancellation::default());
        let work = bulkcrawl::discovery::map_json(
            url,
            json!({"limit":limit,"search":search}).to_string(),
            cancel.clone(),
        );
        tokio::select! { biased;
            _ = ct.cancelled() => { cancel.cancel(); anyhow::bail!("Operation cancelled") },
            result = work => Ok(serde_json::from_str(&result?)?),
        }
    }

    pub async fn close(&self) {
        bulkcrawl::client::close_idle(self.client.id).await;
    }
}

// Persistent local servers parse large, short-lived DOMs on multiple workers.
// Return unused glibc pages between jobs without affecting library bindings.
#[cfg(any(feature = "mcp", feature = "rest"))]
pub fn release_free_pages() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    // SAFETY: malloc_trim is thread-safe, takes only a padding size and
    // never frees live allocations.
    unsafe {
        libc::malloc_trim(0);
    }
}

async fn collect(batch: CrawlBatch, limit: usize, ct: &CancellationToken) -> Result<Vec<Value>> {
    let result = async {
        let mut pages = Vec::new();
        let mut bytes = 0usize;
        loop {
            let next = tokio::select! { biased;
                _ = ct.cancelled() => anyhow::bail!("Operation cancelled"),
                result = batch.next_json() => result?,
            };
            let Some(page) = next else {
                break;
            };
            bytes = bytes.saturating_add(page.len());
            ensure!(
                bytes <= 64 * 1024 * 1024,
                "Result exceeds 64 MiB; reduce maxPages or output formats"
            );
            pages.push(serde_json::from_str(&page)?);
            if pages.len() >= limit {
                break;
            }
        }
        Ok(pages)
    }
    .await;
    let closed = batch.close().await;
    let result = result?;
    closed?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_override_preserves_configured_timezone_and_identity() {
        let config = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            config.path(),
            r#"{"location":{"languages":["en-US"],"timezone":"Europe/Stockholm"}}"#,
        )
        .unwrap();
        let engine = Engine::new(Some(config.path())).unwrap();
        let options: PageOptions =
            serde_json::from_value(json!({"languages":["sv-SE","sv"]})).unwrap();
        let merged = engine.options(&options).unwrap();
        assert_eq!(merged.client_id, Some(engine.client.id));
        let location = merged.location.unwrap();
        assert_eq!(location.timezone.as_deref(), Some("Europe/Stockholm"));
        assert_eq!(location.languages.unwrap(), ["sv-SE", "sv"]);
    }

    #[cfg(feature = "mcp")]
    #[test]
    fn configured_browser_actions_are_not_advertised_as_read_only() {
        let config = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(
            config.path(),
            json!({"webCrawler":{"actions":[{"type":"click","selector":"#submit"}]}}).to_string(),
        )
        .unwrap();
        assert!(!Engine::new(Some(config.path())).unwrap().read_only_crawls);
        assert!(Engine::new(None).unwrap().read_only_crawls);
    }
}

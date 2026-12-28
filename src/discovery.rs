use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::time::Duration;

use anyhow::{Result, anyhow, ensure};
use bulkcrawl_core::map::{self, MapOptions};
use icu_collator::Collator;
use tokio::sync::Notify;

#[derive(Default)]
pub struct MapCancellation {
    cancelled: AtomicBool,
    wake: Notify,
}

impl MapCancellation {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }
}

struct CancelOnDrop(Arc<MapCancellation>);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub async fn map_json(
    url: String,
    options: String,
    cancellation: Arc<MapCancellation>,
) -> Result<String> {
    let opts: MapOptions = serde_json::from_str(&options)?;
    ensure!(
        (1000..=150_000).contains(&opts.timeout),
        "Invalid map timeout"
    );
    let budget = Duration::from_millis(opts.timeout);
    let worker = Arc::clone(&cancellation);
    let _guard = CancelOnDrop(Arc::clone(&cancellation));
    let task = crate::blocking::run(move || -> Result<String> {
        let collator = Collator::try_new(Default::default(), Default::default())
            .map_err(|e| anyhow!("{e}"))?;
        let result = map::map(&url, &opts, &worker.cancelled, |a, b| {
            collator.compare(a, b)
        })?;
        Ok(serde_json::to_string(&result)?)
    });
    tokio::select! {
        result = task => result?,
        () = tokio::time::sleep(budget) => Err(anyhow!("Map timed out")),
        () = cancellation.wake.notified() => Err(anyhow!("Map cancelled")),
    }
}

pub fn summarize_paths_json(urls: Vec<String>, options: &str) -> Result<String> {
    let opts = serde_json::from_str(options)?;
    let collator =
        Collator::try_new(Default::default(), Default::default()).map_err(|e| anyhow!("{e}"))?;
    let result = bulkcrawl_core::paths::summarize(&urls, &opts, |a, b| collator.compare(a, b));
    Ok(serde_json::to_string(&result)?)
}

pub async fn seed_search_json(query: String, options: String) -> Result<String> {
    let options: bulkcrawl_core::search::SearchOptions = serde_json::from_str(&options)?;
    let config = bulkcrawl_core::search::SearchConfig {
        api_key: std::env::var("BRAVE_API_KEY").unwrap_or_default(),
        safe_search: Some(std::env::var("BRAVE_SAFE_SEARCH").unwrap_or_else(|_| "moderate".into())),
    };
    let result = crate::blocking::run(move || {
        bulkcrawl_core::search::seed_search(&query, &options, &config, |url, headers| {
            let response = bulkcrawl_core::http::fetch_text_content(
                url,
                &bulkcrawl_core::http::FetchTextOptions {
                    headers: headers.clone(),
                    ..Default::default()
                },
                &AtomicBool::new(false),
            )?;
            ensure!((200..300).contains(&response.status), "Search failed");
            Ok(serde_json::from_str(&response.content)?)
        })
    })
    .await?;
    Ok(serde_json::to_string(&result)?)
}

pub async fn seed_domain_json(domain: String, options: String) -> Result<String> {
    let options: bulkcrawl_core::seed::Options = serde_json::from_str(&options)?;
    let cancellation = Arc::new(MapCancellation::default());
    let worker = Arc::clone(&cancellation);
    let _guard = CancelOnDrop(cancellation);
    let result = crate::blocking::run(move || {
        bulkcrawl_core::seed::seed_domain(&domain, &options, &worker.cancelled)
    })
    .await??;
    Ok(serde_json::to_string(&result)?)
}

/// Reference seeding errors warn and fall back to the root URL.
pub async fn deep_seeds(root: &str, options: &bulkcrawl_core::deep::DeepOptions) -> Vec<String> {
    let Some(mut seed) = options
        .seed_options
        .clone()
        .filter(|v| v.get("sources").is_some())
    else {
        return vec![];
    };
    let root_url = url::Url::parse(root).ok();
    let scope = root_url
        .as_ref()
        .filter(|_| options.restrict_to_start_path)
        .map(|u| u.path().trim_end_matches('/'))
        .filter(|p| !p.is_empty());
    if seed
        .get("restrictToStartPath")
        .is_none_or(serde_json::Value::is_null)
    {
        seed["restrictToStartPath"] = options.restrict_to_start_path.into();
    }
    if seed.get("pathScope").is_none_or(serde_json::Value::is_null)
        && let Some(scope) = scope
    {
        seed["pathScope"] = scope.into();
    }
    if seed.get("maxUrls").is_none_or(serde_json::Value::is_null)
        && let Some(max) = options.max_pages
    {
        seed["maxUrls"] = max.into();
    }
    let path_scope = seed["pathScope"]
        .as_str()
        .map(|s| format!("/{}", s.trim_matches('/')))
        .filter(|s| s != "/");
    let result = seed_domain_json(root.into(), seed.to_string()).await;
    match result.and_then(|wire| Ok(serde_json::from_str::<serde_json::Value>(&wire)?)) {
        Ok(result) => result["seeds"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|s| s["status"] != "not_valid")
            .filter_map(|s| s["url"].as_str().map(str::to_owned))
            .filter(|candidate| {
                let Some(scope) = path_scope.as_deref() else {
                    return true;
                };
                let Ok(url) = url::Url::parse(candidate) else {
                    return false;
                };
                if let Some(root) = root_url.as_ref() {
                    use url::Position;
                    let host = &url[Position::BeforeHost..Position::AfterPort];
                    let root_host = &root[Position::BeforeHost..Position::AfterPort];
                    if host.trim_start_matches("www.") != root_host.trim_start_matches("www.") {
                        return false;
                    }
                }
                let path = url.path().trim_end_matches('/');
                path == scope
                    || path.starts_with(&format!("{scope}/"))
                    || (options.include_document_links
                        && [
                            "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "rtf", "csv",
                            "odt", "ods", "odp", "jpg", "png", "gif", "webp", "tiff",
                        ]
                        .contains(
                            &path
                                .rsplit('.')
                                .next()
                                .unwrap_or("")
                                .to_lowercase()
                                .as_str(),
                        ))
            })
            .collect(),
        Err(error) => {
            eprintln!("Failed to seed start URLs for deep crawl: {error}");
            vec![]
        }
    }
}

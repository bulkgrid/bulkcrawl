use crate::{CrawlData, CrawlOptions};
use anyhow::Result;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
struct Cancel(Arc<AtomicBool>);
impl Drop for Cancel {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub async fn direct(
    client: &bulkcrawl_core::http::DirectClient,
    url: &str,
    options: &CrawlOptions,
) -> Result<CrawlData> {
    let response = client
        .get(url)
        .await
        .map_err(|e| probe_error(url, options, e))?;
    // Keep small responses on the current worker. Move expensive parsing
    // off the I/O runtime to preserve responsiveness on large pages.
    let data = if response.content.len() > 16 * 1024 {
        let url = url.to_owned();
        let options = options.clone();
        crate::blocking::run(move || process(&url, &options, response)).await?
    } else {
        process(url, options, response)
    };
    data.ok_or_else(|| anyhow::anyhow!("HTTP-only crawl unexpectedly requested a browser"))
}

pub async fn probe(
    url: &str,
    options: &CrawlOptions,
    pool: &Arc<bulkcrawl_core::http::ConnectionPool>,
) -> Result<Option<CrawlData>> {
    if !options.use_http && !bulkcrawl_core::documents::likely_url(url) {
        return Ok(None);
    }
    let cancel = Cancel(Arc::new(AtomicBool::new(false)));
    let flag = cancel.0.clone();
    let requested = url.to_owned();
    let mut fetch = bulkcrawl_core::http::FetchTextOptions {
        connection_pool: Some(pool.clone()),
        download_policy: true,
        ..bulkcrawl_core::http::FetchTextOptions::for_crawl(options)
    };
    if let Some(language) = options.location.as_ref().and_then(|l| l.accept_language()) {
        fetch
            .headers
            .retain(|k, _| !k.eq_ignore_ascii_case("accept-language"));
        fetch.headers.insert("Accept-Language".into(), language);
    }
    // Keep decoding and extraction on the same worker as the network read.
    // The transport deadline still ends when the body has arrived.
    let timeout = std::time::Duration::from_millis(options.timeout);
    let worker_options = options.clone();
    let received = Arc::new(AtomicBool::new(false));
    let finished = received.clone();
    let work = crate::blocking::run(move || {
        let response = bulkcrawl_core::http::fetch_bytes(&requested, &fetch, &flag)?;
        finished.store(true, Ordering::Release);
        Ok::<_, anyhow::Error>(process(&requested, &worker_options, response))
    });
    tokio::pin!(work);
    let result = match tokio::time::timeout(timeout, &mut work).await {
        Ok(result) => result,
        Err(_) if received.load(Ordering::Acquire) => work.await,
        Err(_) => anyhow::bail!("Crawl timed out after {}ms", options.timeout),
    };
    match result {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(error)) => Err(probe_error(url, options, error)),
        Err(_) => anyhow::bail!("HTTP probe worker failed"),
    }
}

fn probe_error(url: &str, options: &CrawlOptions, error: anyhow::Error) -> anyhow::Error {
    if error.to_string().contains("robots")
        || error.to_string().starts_with("Robots")
        || error.to_string().starts_with("Crawl policy")
        || error.to_string().starts_with("Crawl delay")
    {
        return error;
    }
    let message = error.to_string().to_lowercase();
    if message.contains("timeout") || message.contains("timed out") || message.contains("deadline")
    {
        return anyhow::anyhow!("Crawl timed out after {}ms", options.timeout);
    }
    anyhow::anyhow!("Failed to fetch HTML from {url}: fetch failed")
}

fn process(
    url: &str,
    options: &CrawlOptions,
    result: bulkcrawl_core::http::FetchTextResult<Vec<u8>>,
) -> Option<CrawlData> {
    if let Some(data) = bulkcrawl_core::documents::capture_bytes(url, &result, options) {
        return Some(data);
    }
    if !options.use_http {
        return None;
    }
    let bytes = result.content;
    let content_type = if bulkcrawl_core::download::html(&bytes) {
        Some("text/html".into())
    } else {
        result.content_type
    };
    let response = bulkcrawl_core::access::AccessResponse {
        content: {
            let mut text = String::from_utf8(bytes)
                .unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
            let bom = text.len() - text.trim_start_matches('\u{feff}').len();
            if bom > 0 {
                text.drain(..bom);
            }
            text
        },
        status: Some(result.status.into()),
        headers: result.headers,
        content_type,
        redirected_url: result.final_url,
        ..Default::default()
    };
    let bulkcrawl_core::routing::Route::Http(prepared) =
        bulkcrawl_core::routing::prepare(&response, options, url)
    else {
        return None;
    };
    Some(bulkcrawl_core::http_crawl::data_prepared(
        url,
        response,
        options,
        result.response_time_ms,
        prepared,
    ))
}

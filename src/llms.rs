use bulkcrawl_core::{
    http::{FetchTextOptions, FetchTextResult},
    llms,
};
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
pub async fn probe(
    url: &str,
    options: &crate::CrawlOptions,
    pool: &Arc<bulkcrawl_core::http::ConnectionPool>,
) -> Option<(String, FetchTextResult)> {
    if !options.use_llms_txt || !options.formats.contains(&crate::Format::Markdown) {
        return None;
    }
    let text_url = llms::markdown_url(url)?;
    let mut fetch = FetchTextOptions {
        connection_pool: Some(pool.clone()),
        skip_zip_archives: true,
        ..FetchTextOptions::for_crawl(options)
    };
    fetch
        .headers
        .insert("Accept".into(), "text/plain, text/html, */*".into());
    let cancel = Cancel(Arc::new(AtomicBool::new(false)));
    let flag = cancel.0.clone();
    let target = text_url.clone();
    let response = tokio::time::timeout(
        std::time::Duration::from_millis(options.timeout),
        crate::blocking::run(move || {
            bulkcrawl_core::http::fetch_text_content(&target, &fetch, &flag)
        }),
    )
    .await
    .ok()?
    .ok()?
    .ok()?;
    if response.status == 429 || llms::accepted(&response) {
        Some((text_url, response))
    } else {
        None
    }
}

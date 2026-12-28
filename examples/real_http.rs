//! Bulkcrawl fixed-list adapter. See benchmarks/scale/real.
#[path = "../benchmarks/scale/real/run.rs"]
mod run;
use anyhow::Result;
use bulkcrawl::batch::CrawlBatch;
use run::{AGENT, Run, TIMEOUT_MS};
use serde_json::json;

#[tokio::main]
async fn main() -> Result<()> {
    let mut run = Run::read()?;
    let replay = run.urls.iter().all(|u| u.starts_with("http://127.0.0.1:"));
    let options = serde_json::from_value(json!({
        "networkPolicy": if replay { "local" } else { "public" },
        "userAgent": AGENT, "timeout": TIMEOUT_MS,
        "httpOnly": true, "useHttp": true, "pacingMinMs": 0, "pacingMaxMs": 0,
        "formats": if run.markdown {vec!["links","markdown"]} else {vec!["links"]}
    }))?;
    let batch = CrawlBatch::start(std::mem::take(&mut run.urls), options, run.workers)?;
    while let Some(record) = batch.next_result().await? {
        if let Some(data) = record.data {
            let links = data.content.links.as_deref().unwrap_or_default();
            let md = data
                .content
                .markdown
                .as_ref()
                .map_or("", |m| m.content.as_str());
            run.record(
                &record.url,
                data.status,
                links.iter().map(|l| l.href.as_str()),
                md,
                data.response_time_ms,
            );
        } else {
            let status = record.error.and_then(|e| e.status_code).unwrap_or_default();
            run.record(&record.url, status, std::iter::empty(), "", 0);
        }
    }
    batch.close().await?;
    Ok(())
}

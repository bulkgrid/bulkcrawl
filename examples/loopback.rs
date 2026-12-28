//! Run with cargo run --release --example loopback -- 100000 markdown 16
#[path = "../benchmarks/scale/site.rs"]
mod site;
use anyhow::{Context, Result, ensure};
use bulkcrawl::batch::CrawlBatch;
use serde_json::json;

#[tokio::main]
async fn main() -> Result<()> {
    let mut run = site::Run::start().await?;
    let options = serde_json::from_value(json!({
        "maxDepth": 10, "maxPages": run.count,
        "crawlOptions": {
            "networkPolicy": "local", "httpOnly": true, "useHttp": true,
            "concurrency": run.workers, "pacingMinMs": 0, "pacingMaxMs": 0,
            "formats": [if run.markdown { "markdown" } else { "links" }]
        }
    }))?;
    let batch = CrawlBatch::start_deep(run.root.clone(), options)?;
    while let Some(record) = batch.next_result().await? {
        ensure!(record.success, "Failed {}: {:?}", record.url, record.error);
        let data = record.data.context("missing result data")?;
        run.record(
            &record.url,
            data.status,
            data.content.markdown.as_ref().map(|md| md.content.as_str()),
        )?;
    }
    batch.close().await?;
    run.finish("bulkcrawl")
}

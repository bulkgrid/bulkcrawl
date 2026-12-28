//! Shared wire format for fixed-list HTTP benchmarks. One JSON line per result.
use anyhow::{Result, ensure};
use serde_json::json;
use std::io;

pub const AGENT: &str = "BulkcrawlBenchmark/0.1";
pub const TIMEOUT_MS: u64 = 20_000;

pub struct Run {
    pub urls: Vec<String>,
    pub workers: usize,
    pub markdown: bool,
    pub dump: bool,
    live_start: Option<std::time::Instant>,
}

impl Run {
    pub fn read() -> Result<Self> {
        let config: serde_json::Value = serde_json::from_reader(io::stdin())?;
        let urls: Vec<String> = serde_json::from_value(config["urls"].clone())?;
        let workers: usize = serde_json::from_value(config["workers"].clone())?;
        ensure!(workers > 0 && !urls.is_empty());
        ensure!(
            urls.iter()
                .all(|u| u.starts_with("https://") || u.starts_with("http://127.0.0.1:"))
        );
        let live_start = urls
            .iter()
            .any(|url| url.starts_with("https://"))
            .then(std::time::Instant::now);
        Ok(Self {
            live_start,
            urls,
            workers,
            markdown: serde_json::from_value(config["markdown"].clone())?,
            dump: serde_json::from_value(config["dump"].clone())?,
        })
    }

    pub fn record<'a>(
        &self,
        url: &str,
        status: i64,
        links: impl ExactSizeIterator<Item = &'a str>,
        md: &str,
        fetch_ms: u64,
    ) {
        let mut row = json!({"url":url,"status":status,"links":links.len(),"bytes":md.len()});
        if let Some(start) = self.live_start {
            row["completedMs"] = json!(start.elapsed().as_millis());
            row["fetchMs"] = json!(fetch_ms);
        }
        if self.dump {
            row["markdown"] = json!(md);
            row["hrefs"] = json!(links.collect::<Vec<_>>());
        }
        println!("{row}");
    }
}

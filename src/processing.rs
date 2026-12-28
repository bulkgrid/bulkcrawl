//! Post-capture processing, shared by every public crawl path.
use crate::{CrawlOptions, CrawlResult, hooks::HookSession};
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}
fn iso(ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(ms)
        .unwrap()
        .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
pub async fn apply(
    result: &mut CrawlResult,
    options: &CrawlOptions,
    hub: Option<&Arc<HookSession>>,
) {
    let url = result.url.clone();
    if let Some(chunking) = &options.chunking {
        if let Err(error) = bulkcrawl_core::chunking::apply(result, chunking) {
            eprintln!("Chunking failed for {url}: {error}");
        }
        if let Some(hub) = hub.as_ref().filter(|hub| hub.has_hook("estimateChunks"))
            && let Some(data) = result.data.as_mut()
            && let Some(chunks) = &mut data.content.chunks
        {
            let reply = hub
                .fire(
                    "estimateChunks",
                    None,
                    serde_json::json!({"chunks":chunks}),
                    options.timeout,
                )
                .await;
            if let Some(estimates) = reply
                .get("estimates")
                .and_then(serde_json::Value::as_array)
                .filter(|estimates| Some(estimates.len()) == chunks.as_array().map(Vec::len))
            {
                for (chunk, estimate) in chunks.as_array_mut().unwrap().iter_mut().zip(estimates) {
                    chunk["tokenEstimate"] = estimate.clone();
                }
            } else {
                data.content.chunks = None;
                data.content.chunking = None;
                eprintln!("Chunk estimator failed for {url}; continuing");
            }
        }
    }

    let Some(config) = &options.extraction else {
        return;
    };
    let Some(args) = bulkcrawl_core::extraction::prepare(result, config) else {
        return;
    };
    let strategy = config.strategy.as_ref().unwrap();
    let started = now_ms();
    let output = if strategy["__callback"] == true {
        if let Some(hub) = hub.filter(|h| h.has_hook("extract")) {
            let reply = hub
                .fire(
                    "extract",
                    None,
                    serde_json::json!({"args":args}),
                    options.timeout,
                )
                .await;
            if let (Some(metadata), Some(data)) =
                (reply.pointer("/args/metadata"), result.data.as_mut())
                && data.content.metadata.is_some()
                && metadata.is_object()
            {
                data.content.metadata = Some(metadata.clone());
            }
            if reply.get("error").is_none() {
                reply.get("output").cloned()
            } else {
                eprintln!("Extraction callback failed for {url}; continuing");
                None
            }
        } else {
            None
        }
    } else {
        let strategy = strategy.clone();
        match crate::blocking::run(move || bulkcrawl_core::extraction::run(&strategy, &args)).await
        {
            Ok(Ok(value)) => value,
            Ok(Err(error)) => {
                eprintln!("Extraction failed for {url}: {error}");
                None
            }
            Err(error) => {
                eprintln!("Extraction failed for {url}: {error}");
                None
            }
        }
    };
    if let (Some(output), Some(data)) = (output, result.data.as_mut()) {
        let completed = now_ms();
        data.content.extracted_content = Some(output);
        data.content.extract_started_at = Some(iso(started));
        data.content.extract_completed_at = Some(iso(completed));
        data.content.extract_time_ms = Some(completed - started);
    }
}

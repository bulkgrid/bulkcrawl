//! Response-stage interception for main-document navigations only.
use crate::{CrawlData, CrawlOptions};
use anyhow::{Context, Result};
use base64::{Engine, engine::general_purpose::STANDARD};
use chromiumoxide::{
    Page,
    cdp::browser_protocol::{
        fetch, io,
        network::{ErrorReason, ResourceType},
        page::FrameId,
    },
};
use futures::StreamExt;
use std::{collections::BTreeMap, time::Instant};
pub struct Guard {
    pub results: tokio::sync::mpsc::Receiver<Result<CrawlData>>,
    pub activity: tokio::sync::watch::Receiver<bool>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for Guard {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl Guard {
    pub async fn start(
        page: &Page,
        url: &str,
        options: &CrawlOptions,
        frame: FrameId,
    ) -> Result<Self> {
        let mut events = page.event_listener::<fetch::EventRequestPaused>().await?;
        let mut patterns = vec![fetch::RequestPattern {
            url_pattern: Some("http*".into()),
            resource_type: Some(ResourceType::Document),
            request_stage: Some(fetch::RequestStage::Response),
        }];
        if options.block_ads || options.block_media || options.request_rules.is_some() {
            patterns.push(fetch::RequestPattern {
                url_pattern: Some("*".into()),
                // Only document requests run crawl rules. Leave subresources
                // on the guarded transport unless we need to filter them too.
                resource_type: (!options.block_ads && !options.block_media)
                    .then_some(ResourceType::Document),
                request_stage: Some(fetch::RequestStage::Request),
            });
        }
        page.execute(fetch::EnableParams::builder().patterns(patterns).build())
            .await?;
        let page = page.clone();
        let url = url.to_owned();
        let options = options.clone();
        let (sender, results) = tokio::sync::mpsc::channel(1);
        let (active, activity) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(async move {
            let started = Instant::now();
            while let Some(event) = events.next().await {
                if event.response_status_code.is_none() && event.response_error_reason.is_none() {
                    if event.resource_type == ResourceType::Document
                        && let Some(rules) = &options.request_rules
                    {
                        let rules = rules.clone();
                        let target = event.request.url.clone();
                        let fetch = bulkcrawl_core::http::FetchTextOptions {
                            proxy: options
                                .transport_proxy
                                .clone()
                                .or_else(|| options.proxy.clone()),
                            user_agent: options.user_agent.clone(),
                            timeout_ms: options.timeout,
                            ..Default::default()
                        };
                        let checked = crate::blocking::run(move || {
                            let deadline =
                                Instant::now() + std::time::Duration::from_millis(fetch.timeout_ms);
                            rules.check(
                                &url::Url::parse(&target)?,
                                &fetch,
                                &std::sync::atomic::AtomicBool::new(false),
                                deadline,
                            )
                        })
                        .await;
                        if !matches!(&checked, Ok(Ok(()))) {
                            let message = checked
                                .err()
                                .map(|e| e.to_string())
                                .unwrap_or_else(|| "Blocked by robots.txt or crawl policy".into());
                            let _ = page
                                .execute(fetch::FailRequestParams::new(
                                    event.request_id.clone(),
                                    ErrorReason::BlockedByClient,
                                ))
                                .await;
                            let _ = sender.send(Err(anyhow::anyhow!(message))).await;
                            break;
                        }
                    }
                    let command = if crate::request_policy::blocked(
                        &event.request.url,
                        options.block_ads,
                        options.block_media,
                    ) {
                        page.execute(fetch::FailRequestParams::new(
                            event.request_id.clone(),
                            ErrorReason::BlockedByClient,
                        ))
                        .await
                        .map(|_| ())
                    } else {
                        page.execute(fetch::ContinueRequestParams::new(event.request_id.clone()))
                            .await
                            .map(|_| ())
                    };
                    if let Err(error) = command {
                        let _ = sender.send(Err(error.into())).await;
                        break;
                    }
                    continue;
                }
                let headers: BTreeMap<_, _> = event
                    .response_headers
                    .iter()
                    .flatten()
                    .map(|h| (h.name.to_ascii_lowercase(), h.value.clone()))
                    .collect();
                let kind = bulkcrawl_core::download::header(&headers, "content-type")
                    .split(';')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                let attachment = bulkcrawl_core::download::header(&headers, "content-disposition")
                    .to_ascii_lowercase()
                    .starts_with("attachment");
                if event.frame_id != frame
                    || event
                        .response_status_code
                        .is_none_or(|s| !(200..300).contains(&s))
                    || (!attachment
                        && ["text/html", "application/xhtml+xml"].contains(&kind.as_str()))
                {
                    if let Err(e) = page
                        .execute(fetch::ContinueRequestParams::new(event.request_id.clone()))
                        .await
                    {
                        let _ = sender.send(Err(e.into())).await;
                        break;
                    }
                    continue;
                }
                let _ = active.send(true);
                let result: Result<Option<CrawlData>> = async {
                    let stream = page
                        .execute(fetch::TakeResponseBodyAsStreamParams::new(
                            event.request_id.clone(),
                        ))
                        .await?
                        .result
                        .stream;
                    let body: Result<Vec<u8>> = async {
                        let mut bytes = vec![];
                        loop {
                            let part = page
                                .execute(
                                    io::ReadParams::builder()
                                        .handle(stream.clone())
                                        .size(8192)
                                        .build()
                                        .map_err(anyhow::Error::msg)?,
                                )
                                .await?
                                .result;
                            if part.base64_encoded == Some(true) {
                                bytes.extend(STANDARD.decode(&part.data)?);
                            } else {
                                bytes.extend(part.data.as_bytes());
                            }
                            if part.eof
                                || (bytes.len() >= 512
                                    && bulkcrawl_core::download::classify(
                                        &event.request.url,
                                        &headers,
                                        &bytes,
                                        false,
                                    ) == bulkcrawl_core::download::Decision::Skip)
                            {
                                break;
                            }
                        }
                        Ok(bytes)
                    }
                    .await;
                    let _ = page.execute(io::CloseParams::new(stream)).await;
                    let bytes = body?;
                    let response = bulkcrawl_core::http::FetchTextResult {
                        content: STANDARD.encode(&bytes),
                        content_type: headers.get("content-type").cloned(),
                        headers: headers.clone(),
                        status: event.response_status_code.unwrap() as u16,
                        final_url: Some(event.request.url.clone()),
                        response_time_ms: started.elapsed().as_millis() as u64,
                    };
                    if let Some(data) =
                        bulkcrawl_core::documents::capture(&url, &response, &options, "browser")?
                    {
                        return Ok(Some(data));
                    }
                    // Replay consumed page bytes so Chromium can render and execute its scripts.
                    let html = bulkcrawl_core::download::html(&bytes);
                    let mut replay = headers.clone();
                    for name in ["content-length", "content-encoding", "transfer-encoding"] {
                        replay.remove(name);
                    }
                    if html {
                        replay.insert("content-type".into(), "text/html; charset=utf-8".into());
                        replay.remove("content-disposition");
                    }
                    page.execute(
                        fetch::FulfillRequestParams::builder()
                            .request_id(event.request_id.clone())
                            .response_code(event.response_status_code.unwrap())
                            .response_headers(
                                replay
                                    .into_iter()
                                    .map(|(name, value)| fetch::HeaderEntry::new(name, value)),
                            )
                            .body(STANDARD.encode(bytes))
                            .build()
                            .map_err(anyhow::Error::msg)?,
                    )
                    .await?;
                    Ok(None)
                }
                .await;
                match result {
                    Ok(None) => {
                        let _ = active.send(false);
                    }
                    result => {
                        let _ = sender
                            .send(result.and_then(|v| v.context("Missing capture")))
                            .await;
                        let _ = page
                            .execute(fetch::FailRequestParams::new(
                                event.request_id.clone(),
                                ErrorReason::Aborted,
                            ))
                            .await;
                        break;
                    }
                }
            }
        });
        Ok(Self {
            results,
            activity,
            task,
        })
    }
}

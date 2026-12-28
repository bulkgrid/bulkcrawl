//! Automatic readiness for text reads without a caller-supplied wait.
//! Listen before navigation so a fetch started by a parser script is visible.
//! Never wrap application APIs or keep response bodies to detect activity.
use crate::{CrawlOptions, Format};
use chromiumoxide::{
    Page,
    cdp::browser_protocol::{
        network::{
            EventLoadingFailed, EventLoadingFinished, EventRequestWillBeSent, RequestId,
            ResourceType,
        },
        page::FrameId,
    },
    listeners::EventStream,
};
use futures::StreamExt;
use std::{collections::HashSet, time::Duration};
use tokio::time::{Instant, timeout_at};

const RESPONSE_GRACE: Duration = Duration::from_millis(90);
// A quiet DOM alone is not enough while data is in flight. Compare two
// readable renders far enough apart to allow chained requests to finish.
const STABLE_INTERVAL: Duration = Duration::from_millis(1500);

pub(crate) fn checks_content(options: &CrawlOptions) -> bool {
    options.wait_until.as_deref() != Some("commit")
        && options.formats.iter().any(|f| {
            matches!(
                f,
                Format::Markdown | Format::Text | Format::CleanHtml | Format::Links
            )
        })
}

pub(crate) fn automatic(options: &CrawlOptions) -> bool {
    options.wait_after_load == 0
        && options
            .wait_for_selector
            .as_deref()
            .is_none_or(str::is_empty)
        && checks_content(options)
}

// Keep only request IDs for this navigation. An unbounded stream of
// requests must never produce an unbounded set of outstanding work.
const MAX_IN_FLIGHT: usize = 512;

pub(crate) struct Activity {
    frame: FrameId,
    starts: EventStream<EventRequestWillBeSent>,
    finishes: EventStream<EventLoadingFinished>,
    failures: EventStream<EventLoadingFailed>,
    pending: HashSet<RequestId>,
    last_response: Option<Instant>,
}

impl Activity {
    pub async fn subscribe(page: &Page, frame: FrameId) -> anyhow::Result<Self> {
        let (starts, finishes, failures) = tokio::try_join!(
            page.event_listener::<EventRequestWillBeSent>(),
            page.event_listener::<EventLoadingFinished>(),
            page.event_listener::<EventLoadingFailed>(),
        )?;
        Ok(Self {
            frame,
            starts,
            finishes,
            failures,
            pending: HashSet::new(),
            last_response: None,
        })
    }

    async fn next(&mut self) {
        // Drain starts before completions when both streams are ready.
        // Redirects reuse request IDs. Failed requests also release the wait.
        tokio::select! {
            biased;
            Some(ev) = self.starts.next() => {
                if ev.frame_id.as_ref() == Some(&self.frame)
                    && matches!(ev.r#type, Some(ResourceType::Script | ResourceType::Fetch | ResourceType::Xhr))
                    && self.pending.len() < MAX_IN_FLIGHT
                {
                    self.pending.insert(ev.request_id.clone());
                }
            }
            Some(ev) = self.finishes.next() => {
                if self.pending.remove(&ev.request_id) {
                    self.last_response = Some(Instant::now());
                }
            }
            Some(ev) = self.failures.next() => {
                self.pending.remove(&ev.request_id);
            }
            else => std::future::pending::<()>().await,
        }
    }

    // Consume events as they arrive, including during navigation, instead
    // of queuing the page's entire request history or spawning a worker.
    pub async fn during<F: Future>(&mut self, future: F) -> F::Output {
        tokio::pin!(future);
        loop {
            tokio::select! {
                result = &mut future => return result,
                _ = self.next() => {}
            }
        }
    }

    pub async fn settle(mut self, page: &Page, deadline: Instant) {
        let now = Instant::now();
        // Leave time for the existing loading indicators and final snapshot.
        let budget = (deadline.saturating_duration_since(now) / 3).min(Duration::from_secs(6));
        if budget < Duration::from_millis(100) {
            return;
        }
        let end = now + budget;
        let _ = timeout_at(end, async {
            let mut sample = None;
            let mut recheck = end;
            while Instant::now() < end {
                let probe = format!(
                    "({})({}, {})",
                    include_str!("page_scripts/settleContent.js"),
                    budget.as_millis(),
                    now.elapsed().as_millis()
                );
                let Ok(render) = self.during(crate::actions::evaluate(page, probe)).await else {
                    break;
                };
                let quiet = self
                    .last_response
                    .is_none_or(|t| t.elapsed() >= RESPONSE_GRACE);
                if self.pending.is_empty() && quiet {
                    break;
                }
                // Sparse and explicitly busy pages return null. Let them
                // use the full budget even if their text is unchanged.
                if render.is_null() {
                    sample = None;
                    recheck = end;
                } else if sample.as_ref() != Some(&render) {
                    sample = Some(render);
                    recheck = (Instant::now() + STABLE_INTERVAL).min(end);
                } else if Instant::now() >= recheck && quiet {
                    break;
                }
                // Wake immediately on completion. The next probe includes
                // a full DOM quiet window, also covering the response grace.
                while !self.pending.is_empty() && Instant::now() < recheck {
                    if timeout_at(recheck, self.next()).await.is_err() {
                        break;
                    }
                }
            }
        })
        .await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_wait_is_limited_to_content_without_explicit_waits() {
        for request in [
            r#"{}"#,
            r#"{"formats":["markdown"]}"#,
            r#"{"formats":["text"],"waitForSelector":"","waitAfterLoad":0}"#,
            r#"{"formats":["links","rawHtml"]}"#,
            r#"{"formats":["cleanHtml"]}"#,
        ] {
            let options = serde_json::from_str(request).unwrap();
            assert!(automatic(&options), "{request}");
        }
        for request in [
            r#"{"formats":[]}"#,
            r#"{"formats":["rawHtml"]}"#,
            r#"{"waitUntil":"commit"}"#,
        ] {
            let options = serde_json::from_str(request).unwrap();
            assert!(!checks_content(&options), "{request}");
            assert!(!automatic(&options), "{request}");
        }
        for request in [r#"{"waitForSelector":"main"}"#, r#"{"waitAfterLoad":80}"#] {
            let options = serde_json::from_str(request).unwrap();
            assert!(checks_content(&options), "{request}");
            assert!(!automatic(&options), "{request}");
        }
    }
}

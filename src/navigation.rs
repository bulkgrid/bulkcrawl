//! Track main-document responses and the requested lifecycle on one subscription.
use anyhow::{Context, Result};
use chromiumoxide::{
    Page,
    cdp::browser_protocol::{
        network::{EventResponseReceived, ResourceType, Response},
        page::{EventLifecycleEvent, FrameId},
    },
    listeners::EventStream,
};
use futures::{FutureExt, StreamExt};
use std::sync::Arc;

pub(crate) struct Navigation {
    pub frame: FrameId,
    responses: EventStream<EventResponseReceived>,
    document: Option<Arc<EventResponseReceived>>,
}

impl Navigation {
    pub async fn subscribe(page: &Page) -> Result<Self> {
        let (frame, responses) = tokio::try_join!(page.mainframe(), page.document_responses(),)?;
        Ok(Self {
            frame: frame.context("Chromium main frame unavailable")?,
            responses,
            document: None,
        })
    }

    fn is_document(&self, event: &EventResponseReceived) -> bool {
        event.r#type == ResourceType::Document && event.frame_id.as_ref() == Some(&self.frame)
    }

    // A redirect can occur after the lifecycle event, while waiting for a
    // selector or executing actions. Never take status or headers from an iframe.
    pub fn latest(&mut self) -> Option<&Response> {
        while let Some(event) = self.responses.next().now_or_never().flatten() {
            if self.is_document(&event) {
                self.document = Some(event);
            }
        }
        self.document.as_ref().map(|event| &event.response)
    }

    pub async fn goto(&mut self, page: &Page, url: &str, wait: &str) -> Result<()> {
        let target = match wait {
            "domcontentloaded" => "DOMContentLoaded",
            "networkidle" => "networkIdle",
            _ => "load",
        };
        let mut lifecycle = page.event_listener::<EventLifecycleEvent>().await?;
        let navigation = page.goto(url);
        tokio::pin!(navigation);
        let mut finished = false;
        loop {
            tokio::select! {
                biased;
                Some(event) = self.responses.next() => {
                    if self.is_document(&event) {
                        self.document = Some(event);
                        if wait == "commit" { return Ok(()) }
                    }
                }
                Some(event) = lifecycle.next() => {
                    if event.frame_id == self.frame && event.name == target
                        && self.document.as_ref().is_some_and(|doc| doc.loader_id == event.loader_id)
                    {
                        return Ok(());
                    }
                }
                result = &mut navigation, if !finished => {
                    result?;
                    finished = true;
                    if wait == "load" { return Ok(()) }
                }
            }
        }
    }
}

use anyhow::{Result, anyhow};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use tokio::sync::Notify;

#[derive(Default)]
pub struct FetchCancellation {
    cancelled: AtomicBool,
    wake: Notify,
}

impl FetchCancellation {
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.wake.notify_one();
    }
}

struct CancelOnDrop(Arc<FetchCancellation>);
impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

pub async fn fetch_text_json(
    url: String,
    options: String,
    cancellation: Arc<FetchCancellation>,
) -> Result<String> {
    let options: bulkcrawl_core::http::FetchTextOptions = serde_json::from_str(&options)?;
    options.validate()?;
    let budget = std::time::Duration::from_millis(options.timeout_ms);
    let _guard = CancelOnDrop(cancellation.clone());
    let worker = cancellation.clone();
    let task = crate::blocking::run(move || -> Result<String> {
        Ok(serde_json::to_string(
            &bulkcrawl_core::http::fetch_text_content(&url, &options, &worker.cancelled)?,
        )?)
    });
    tokio::select! {
        biased;
        () = cancellation.wake.notified() => Err(anyhow!("Fetch cancelled")),
        () = tokio::time::sleep(budget) => Err(anyhow!("Fetch timed out")),
        result = task => result?,
    }
}

//! Opt-in persistent browser sessions for the local agent interface.
//! Reuses the crawler's launcher, proxy relay, locale setup and actions.
use crate::{BrowserSession, CrawlOptions, actions, proxy::BrowserProxy};
use anyhow::{Context, Result, ensure};
use chromiumoxide::{Page, cdp::browser_protocol::target::CreateTargetParams};
use serde_json::{Value, json};
use std::time::Duration;

static CLEANUP: std::sync::Mutex<Vec<tokio::task::JoinHandle<()>>> =
    std::sync::Mutex::new(Vec::new());

/// Await shutdown of sessions dropped during a cancelled or failed open.
pub async fn drain_cleanup() {
    let handles = std::mem::take(&mut *CLEANUP.lock().unwrap());
    for handle in handles {
        let _ = handle.await;
    }
}

pub struct Session {
    browser: Option<BrowserSession>,
    proxy: Option<BrowserProxy>,
    page: Option<Page>,
    options: CrawlOptions,
    pub initial_navigation: Value,
}

impl Session {
    pub async fn open(url: &str, mut options: CrawlOptions) -> Result<Self> {
        crate::validate_url(url)?;
        ensure!(
            options.managed_browser.is_none(),
            "Interactive sessions require local Chrome"
        );
        ensure!(!options.http_only, "Interactive sessions require a browser");
        // A persistent session cannot switch browsers halfway through an action.
        // Select the configured route and stealth profile when opening it.
        options.stealth.get_or_insert(true);
        let proxies = crate::proxy_env::from_env(&options)?;
        if !proxies.is_empty() {
            options.proxy =
                Some(crate::proxy_env::select(&proxies, url, options.client_id).clone());
        }
        crate::validate_options(&options)?;
        let budget = Duration::from_millis(options.timeout);
        let proxy = BrowserProxy::guarded(options.proxy.as_ref(), options.network_policy).await?;
        options.transport_proxy = proxy.transport(options.network_policy);
        let browser = BrowserSession::launch(budget, &options).await?;
        // Install the drop guard before any fallible or cancellable CDP operation.
        let mut session = Self {
            browser: Some(browser),
            proxy: Some(proxy),
            page: None,
            options,
            initial_navigation: Value::Null,
        };
        let browser = &session.browser.as_ref().unwrap().browser;
        let mut context = session.proxy.as_ref().unwrap().context();
        context.dispose_on_detach = Some(true);
        let context = browser.create_browser_context(context).await?;
        let target = CreateTargetParams::builder()
            .url("about:blank")
            .browser_context_id(context)
            .build()
            .map_err(anyhow::Error::msg)?;
        session.page = Some(browser.new_page(target).await?);
        session.initial_navigation = session.navigate(url).await?;
        Ok(session)
    }

    fn page(&self) -> Result<&Page> {
        self.page.as_ref().context("Browser session is closed")
    }

    pub async fn navigate(&self, url: &str) -> Result<Value> {
        crate::validate_url(url)?;
        if let Some(policy) = self.options.network_policy {
            policy.check_url(url)?;
        }
        let mut options = self.options.clone();
        options.formats.clear();
        // Navigation uses the same bounded challenge wait and locale/proxy setup
        // as a crawl, while preserving this page and its storage between calls.
        let deadline = tokio::time::Instant::now() + Duration::from_millis(options.timeout);
        let data = tokio::time::timeout_at(
            deadline,
            crate::capture_page(self.page()?, url, &options, None, deadline, None),
        )
        .await
        .context("Navigation timed out")??;
        Ok(json!({"url":data.redirected_url,"status":data.status,"accessBlock":data.access_block}))
    }

    pub async fn snapshot(&self) -> Result<Value> {
        let page = self.page()?;
        // A click can replace the execution context before the next observation.
        tokio::time::timeout(
            Duration::from_millis(self.options.timeout.min(5000)),
            async {
                loop {
                    if let Ok(value) = actions::evaluate(
                        page,
                        include_str!("page_scripts/localSnapshot.js").into(),
                    )
                    .await
                        && value["readyState"] != "loading"
                    {
                        return Ok(value);
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            },
        )
        .await
        .context("Page snapshot timed out")?
    }

    pub async fn act(&self, action: &Value) -> Result<()> {
        ensure!(
            matches!(
                action["method"].as_str(),
                Some("click" | "fill" | "press" | "scroll" | "waitForSelector")
            ),
            "Unsupported browser action"
        );
        tokio::time::timeout(
            Duration::from_millis(self.options.timeout),
            actions::command(self.page()?, action, self.options.timeout),
        )
        .await
        .context("Browser action timed out")??;
        Ok(())
    }

    pub async fn screenshot(&self) -> Result<Value> {
        use bulkcrawl_core::contract::ScreenshotType;
        Ok(serde_json::to_value(
            actions::screenshot(self.page()?, &ScreenshotType::Screenshot).await?,
        )?)
    }

    pub async fn close(mut self) {
        if let Some(mut browser) = self.browser.take() {
            browser.shutdown().await;
        }
        self.page.take();
        self.proxy.take();
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if let Some(mut browser) = self.browser.take() {
            let proxy = self.proxy.take();
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                let handle = runtime.spawn(async move {
                    browser.shutdown().await;
                    drop(proxy);
                });
                let mut cleanup = CLEANUP.lock().unwrap();
                cleanup.retain(|handle| !handle.is_finished());
                cleanup.push(handle);
            }
        }
    }
}

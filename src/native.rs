mod actions;
mod blocking;
mod certificate;
mod challenge;
pub mod config;
mod context_pool;
pub mod discovery;
mod hook_browser;
pub mod hooks;
pub mod http;
mod http_probe;
#[cfg(feature = "local-browser")]
pub mod interactive;
mod locator;
pub mod memory;
mod navigation;
mod network_proxy;
mod page_options;
mod pool;
mod proxy;
mod proxy_env;
mod rate_limit;
mod readiness;
mod request_policy;
mod scheduler;
mod stealth;
mod telemetry;
pub use bulkcrawl_core::access;
pub use bulkcrawl_core::urls;
pub mod batch;

pub use bulkcrawl_core::contract::{CrawlData, CrawlOptions, CrawlResult, Format};

use anyhow::{Context, Result, anyhow, ensure};
use chromiumoxide::{Browser, BrowserConfig, Page};
use futures::StreamExt;
use std::time::{Duration, Instant};
use tokio::time::timeout;
use url::Url;

async fn read_page_hooked(
    page: &Page,
    url: &str,
    options: &CrawlOptions,
    hub: Option<&std::sync::Arc<hooks::HookSession>>,
    deadline: tokio::time::Instant,
    release: Option<&tokio::sync::Notify>,
) -> Result<CrawlData> {
    let result = capture_page(page, url, options, hub, deadline, release).await;
    if let Err(error) = &result {
        hooks::fire(
            hub,
            "onError",
            Some(page),
            serde_json::json!({"url":url,"options":options,"error":{"message":error.to_string()}}),
            options.timeout,
        )
        .await;
    }
    result
}

async fn capture_page(
    page: &Page,
    url: &str,
    options: &CrawlOptions,
    hub: Option<&std::sync::Arc<hooks::HookSession>>,
    deadline: tokio::time::Instant,
    release: Option<&tokio::sync::Notify>,
) -> Result<CrawlData> {
    let mut configured = options.clone();
    for name in ["onExecutionStarted", "beforeGoto"] {
        if !hub.is_some_and(|hub| hub.has_hook(name)) {
            continue;
        }
        hooks::fire_with_options(
            hub,
            name,
            Some(page),
            serde_json::json!({"url":url}),
            &mut configured,
        )
        .await;
    }
    let navigation = navigation::Navigation::subscribe(page).await?;
    let mut guard =
        download::Guard::start(page, url, &configured, navigation.frame.clone()).await?;
    let captured = tokio::select! {
        biased;
        Some(capture) = guard.results.recv() => return capture,
        result = capture_page_inner(page, url, &mut configured, hub, deadline, navigation) => result,
    };
    // A plain snapshot no longer needs Chrome. Stop intercepting before
    // disposal so late events from closing frames cannot fail a valid read.
    // Keep waiting on active downloads and pages with user callbacks/actions.
    let result = match captured {
        Ok(process) => {
            if let Some(release) = release
                && hub.is_none()
                && !configured.use_interactions
                && configured.managed_browser.is_none()
                && !*guard.activity.borrow()
            {
                drop(guard);
                release.notify_one();
                return process.await;
            }
            tokio::select! {
                biased;
                Some(capture) = guard.results.recv() => return capture,
                result = process => result,
            }
        }
        Err(error) => Err(error),
    };
    // A click can finish before the download body does. Keep its interception
    // alive until the file/skip result arrives or the consumed page is replayed.
    while *guard.activity.borrow() {
        tokio::select! {biased; Some(capture)=guard.results.recv()=>return capture, changed=guard.activity.changed()=>{if changed.is_err(){break;}}}
    }
    result
}

async fn capture_page_inner(
    page: &Page,
    url: &str,
    options: &mut CrawlOptions,
    hub: Option<&std::sync::Arc<hooks::HookSession>>,
    deadline: tokio::time::Instant,
    mut navigation: navigation::Navigation,
) -> Result<impl Future<Output = Result<CrawlData>> + Send + use<>> {
    let started = Instant::now();
    let telemetry = if options.capture_network_requests || options.capture_console_messages {
        Some(telemetry::Capture::start(page, options.capture_console_messages).await?)
    } else {
        None
    };
    if !options.headers.is_empty() {
        use chromiumoxide::cdp::browser_protocol::network::{Headers, SetExtraHttpHeadersParams};
        page.execute(SetExtraHttpHeadersParams::new(Headers::new(
            serde_json::to_value(&options.headers)?,
        )))
        .await?;
    }
    if let Some(agent) = &options.user_agent {
        page.execute(
            chromiumoxide::cdp::browser_protocol::emulation::SetUserAgentOverrideParams::new(agent),
        )
        .await?;
    }
    page_options::location(page, options).await?;
    let wait = options.wait_until.as_deref().unwrap_or("domcontentloaded");
    let mut activity = if readiness::automatic(options) {
        readiness::Activity::subscribe(page, navigation.frame.clone())
            .await
            .ok()
    } else {
        None
    };
    let goto = navigation.goto(page, url, wait);
    if let Some(watch) = &mut activity {
        watch.during(goto).await?;
    } else {
        goto.await?;
    }
    if hub.is_some_and(|hub| hub.has_hook("afterGoto")) {
        let mut event = serde_json::json!({"url":url});
        if let Some(response) = navigation.latest() {
            event["response"] = serde_json::json!({"url":response.url,"status":response.status,"headers":response.headers.inner()});
        }
        hooks::fire_with_options(hub, "afterGoto", Some(page), event, options).await;
    }
    if page.is_stealth() {
        // A rendered challenge may redirect itself after DOMContentLoaded.
        // Preserve the outer crawl deadline and the caller's post-load wait.
        let remaining = deadline
            .saturating_duration_since(tokio::time::Instant::now())
            .saturating_sub(Duration::from_millis(
                options.wait_after_load.saturating_add(500),
            ))
            .min(Duration::from_secs(10));
        challenge::wait(page, url, &mut navigation, remaining).await?;
    }
    // An afterGoto hook can change formats or supply its own wait.
    let check_content = readiness::checks_content(options);
    if let Some(watch) = activity
        && readiness::automatic(options)
    {
        watch.settle(page, deadline).await;
    }
    let capture = hub.is_none()
        && !options.use_interactions
        && !options.process_iframes
        && !options.remove_consent_popups
        && !options.remove_overlay_elements
        && options.css_selector.is_none()
        && options.screenshot.is_none();
    let mut snapshot = None;
    if let Some(selector) = options
        .wait_for_selector
        .as_deref()
        .filter(|s| !s.is_empty())
    {
        let unattended = hub.is_none()
            && options.managed_browser.is_none()
            && !options.use_interactions
            && !page.is_stealth()
            && options.timeout > 10_000;
        let early_capture = check_content
            && capture
            && options.wait_after_load == 0
            && options.body_visibility_behavior.is_none()
            && !options.wait_for_images
            && !options.capture_network_requests
            && !options.capture_console_messages
            && options.managed_browser.is_none()
            && !page.is_stealth();
        tokio::select! {
            biased;
            result = actions::wait_and_capture(page, selector, "visible", options.timeout, early_capture) => {
                snapshot = result.map_err(|_| anyhow!(
                    "Required selector \"{}\" not found within {}ms", selector, options.timeout
                ))?;
            }
            _ = challenge::stalled_verification(page, selector), if unattended => {
                anyhow::bail!("Browser verification blocked the required selector \"{}\"", selector);
            }
        }
    }
    page_options::before_actions(page, options).await?;
    if options.wait_after_load > 0 {
        tokio::time::sleep(Duration::from_millis(options.wait_after_load)).await;
    }
    if snapshot.is_none() && check_content {
        snapshot =
            page_options::wait_for_content(page, deadline, capture, options.wait_after_load == 0)
                .await;
    }
    if options.use_interactions {
        actions::run(page, &options.actions).await?;
        if let Some(config) = &options.virtual_scroll {
            actions::virtual_scroll(page, config).await?;
        } else if actions::scroll_loading_content(page).await.is_err() {
            eprintln!("Automatic scrolling failed; continuing");
        }
    }
    let response = navigation
        .latest()
        .context("Chromium returned no main document HTTP response")?;
    // Detection also runs for status-only crawls: a challenge can return 200.
    let redirected_url = page.url().await?.unwrap_or_else(|| response.url.clone());
    let headers: std::collections::BTreeMap<String, String> = response
        .headers
        .inner()
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            value
                .as_str()
                .map(|value| (key.to_ascii_lowercase(), value.to_owned()))
        })
        .collect();
    page_options::after_actions(page, options).await;
    let mut screenshot = if let Some(kind) = &options.screenshot {
        match actions::screenshot(page, kind).await {
            Ok(image) => Some(image),
            Err(_) => {
                eprintln!("Screenshot failed; continuing");
                None
            }
        }
    } else {
        None
    };
    if hub.is_some_and(|hub| hub.has_hook("beforeRetrieveHtml")) {
        hooks::fire_with_options(
            hub,
            "beforeRetrieveHtml",
            Some(page),
            serde_json::json!({"url":url}),
            options,
        )
        .await;
    }
    let mut payload = access::AccessResponse {
        content: match snapshot {
            Some(html) => html,
            None => page_options::content(page, options).await?,
        },
        status: Some(response.status),
        headers,
        content_type: Some(response.mime_type.clone()),
        redirected_url: Some(redirected_url.clone()),
        ..Default::default()
    };
    let mut pdf_base64 = if options.pdf {
        use base64::Engine;
        let params = chromiumoxide::cdp::browser_protocol::page::PrintToPdfParams::builder()
            .print_background(true)
            .prefer_css_page_size(true)
            .build();
        match page.pdf(params).await {
            Ok(bytes) => Some(base64::engine::general_purpose::STANDARD.encode(bytes)),
            Err(_) => {
                eprintln!("PDF capture failed; continuing");
                None
            }
        }
    } else {
        None
    };
    let mut mhtml_base64 = if options.capture_mhtml {
        use base64::Engine;
        let params = chromiumoxide::cdp::browser_protocol::page::CaptureSnapshotParams::default();
        match page.execute(params).await {
            Ok(snapshot) => Some(
                base64::engine::general_purpose::STANDARD.encode(snapshot.result.data.as_bytes()),
            ),
            Err(_) => {
                eprintln!("MHTML capture failed; continuing");
                None
            }
        }
    } else {
        None
    };
    let (mut network_requests, mut console_messages) = if let Some(telemetry) = telemetry {
        telemetry
            .finish(
                page,
                options.capture_network_requests,
                options.capture_console_messages,
            )
            .await?
    } else {
        (None, None)
    };
    for name in ["beforeReturnResult", "onExecutionEnded"] {
        if !hub.is_some_and(|hub| hub.has_hook(name)) {
            continue;
        }
        let mut raw = serde_json::json!({"content":payload.content,"status":payload.status,"headers":payload.headers,"contentType":payload.content_type,"redirectedUrl":payload.redirected_url});
        if let Some(image) = &screenshot {
            raw["screenshot"] = serde_json::to_value(image)?;
        }
        if let Some(pdf) = &pdf_base64 {
            raw["pdfBase64"] = pdf.clone().into();
        }
        if let Some(mhtml) = &mhtml_base64 {
            raw["mhtmlBase64"] = mhtml.clone().into();
        }
        if let Some(network) = &network_requests {
            raw["networkRequests"] = network.clone();
        }
        if let Some(console) = &console_messages {
            raw["consoleMessages"] = console.clone();
        }
        let mut event = serde_json::json!({"url":url});
        event["result"] = raw;
        let mut patched = hooks::fire_with_options(hub, name, Some(page), event, options).await;
        if let Some(value) = patched.get_mut("result") {
            let network = value
                .get("networkRequests")
                .filter(|v| v.is_array())
                .cloned();
            let console = value
                .get("consoleMessages")
                .filter(|v| v.is_array())
                .cloned();
            let mhtml = value
                .get_mut("mhtmlBase64")
                .and_then(|value| value.take().as_str().map(str::to_owned));
            let pdf = value
                .get_mut("pdfBase64")
                .and_then(|value| value.take().as_str().map(str::to_owned));
            let image = value
                .get_mut("screenshot")
                .and_then(|image| serde_json::from_value(image.take()).ok());
            // Reject malformed callback patches without failing the crawl.
            if let Ok(response) = serde_json::from_value::<access::AccessResponse>(value.take()) {
                payload = response;
                network_requests = network;
                console_messages = console;
                screenshot = image;
                pdf_base64 = pdf;
                mhtml_base64 = mhtml;
            }
        }
    }
    let status = payload.status.unwrap_or(response.status);
    let redirected_url = payload.redirected_url.clone().unwrap_or(redirected_url);
    let headers = payload.headers.clone();
    let access_block = access::detect_access_block(&payload, Some(url));
    let response_time_ms = started.elapsed().as_millis() as u64;
    let mut ssl_certificate = None;
    if options.fetch_ssl_certificate {
        match certificate::capture(page, &redirected_url).await {
            Ok(value) => ssl_certificate = value,
            Err(error) => eprintln!("SSL certificate capture failed: {error}"),
        }
    }
    // This future owns its inputs and cannot issue page commands.
    let requested = url.to_owned();
    let config = options.clone();
    Ok(async move {
        let mut raw_html = None;
        let mut content = if access_block.is_none() && status < 400 {
            // Chrome already rendered the page. Parse its captured HTML locally,
            // avoiding another browser evaluation and a JSON-encoded DOM transfer.
            let html = payload.content;
            let keep_html = config.formats.iter().any(|f| matches!(f, Format::RawHtml));
            let redirected = redirected_url.clone();
            let (processed, original) = crate::blocking::run(move || {
                let document = bulkcrawl_core::content::parser::parse(&html);
                let processed = bulkcrawl_core::content::process(
                    document,
                    &requested,
                    &redirected,
                    &config,
                    status,
                    response_time_ms,
                );
                (processed, keep_html.then_some(html))
            })
            .await?;
            raw_html = original.map(Into::into);
            processed
        } else {
            bulkcrawl_core::content::ContentData {
                metadata: Some(bulkcrawl_core::http_crawl::direct_metadata(
                    &requested,
                    status,
                    response_time_ms,
                )),
                ..Default::default()
            }
        };
        content.network_requests = network_requests;
        content.console_messages = console_messages;
        content.ssl_certificate = ssl_certificate;
        content.screenshot = screenshot;
        content.pdf_base64 = pdf_base64;
        content.mhtml_base64 = mhtml_base64;
        if let Some(meta) = &mut content.metadata {
            meta["xRobotsTag"] = serde_json::json!(headers.get("x-robots-tag"));
            meta["linkHeader"] = serde_json::json!(headers.get("link"));
        }
        Ok(CrawlData {
            content,
            raw_html,
            access_block,
            response_headers: Some(headers),
            redirected_url,
            status,
            response_time_ms,
            fetch_mode: "browser",
        })
    })
}

fn validate_url(url: &str) -> Result<()> {
    let parsed = Url::parse(url)?;
    ensure!(
        matches!(parsed.scheme(), "http" | "https"),
        "Expected an HTTP(S) URL"
    );
    Ok(())
}

struct BrowserSession {
    browser: Browser,
    events: tokio::task::JoinHandle<()>,
    _profile: Option<tempfile::TempDir>,
    owned: bool,
}

impl BrowserSession {
    async fn launch(budget: Duration, options: &CrawlOptions) -> Result<Self> {
        Self::launch_with_profile(budget, options, false).await
    }

    async fn launch_with_profile(
        budget: Duration,
        options: &CrawlOptions,
        short_read: bool,
    ) -> Result<Self> {
        let managed = options
            .managed_browser
            .as_ref()
            .filter(|m| m.enabled || m.cdp_url.is_some());
        if let Some(endpoint) = managed.and_then(|m| m.cdp_url.as_ref()) {
            let (browser, mut handler) =
                timeout(budget, Browser::connect(endpoint.clone())).await??;
            let events =
                tokio::spawn(async move { while let Some(Ok(_)) = handler.next().await {} });
            return Ok(Self {
                browser,
                events,
                _profile: None,
                owned: false,
            });
        }
        let profile = tempfile::tempdir()?;
        let mut builder = BrowserConfig::builder()
            .user_data_dir(profile.path())
            .port(0)
            .new_headless_mode()
            .launch_timeout(budget)
            .request_timeout(budget);
        if let Some(managed) = managed {
            if let Some(path) = &managed.user_data_dir {
                builder = builder.user_data_dir(path);
            }
            if let Some(port) = managed.debugging_port {
                builder = builder.port(port);
            }
            if managed.headless == Some(false) {
                builder = builder.with_head();
            }
            if let Some(host) = &managed.host {
                builder = builder.arg(format!("remote-debugging-address={host}"));
            }
            builder = builder.args(managed.extra_args.clone());
        } else {
            // Crawl pages get their own contexts. Chrome's default New Tab
            // window is unused and otherwise retains extra UI/renderers.
            builder = builder.respect_https_errors().arg("no-startup-window");
            if short_read {
                // Disposable documents seldom run long enough to amortize
                // V8's optimizing compilers. Keep the baseline JIT and Wasm.
                builder = builder.arg(("js-flags", "--no-turbofan --no-maglev"));
            }
            // Owned crawl windows never use address-bar suggestion popups.
            // Recent Chrome versions preload their WebUI documents/renderers
            // per context, even in headless mode. Keep ordinary page targets,
            // rendering and visibility while omitting that unused browser UI.
            // A spare renderer cannot be reused by our next isolated
            // context. Only disable the spare, leaving site isolation on.
            builder = builder.arg((
                "disable-features",
                "WebUIOmniboxPopup,WebUIOmniboxAimPopup,SpareRendererForSitePerProcess",
            ));
        }
        // Opt-in controlled benchmark profile; ordinary crawler defaults are unchanged.
        let profile_mode = std::env::var("BULKCRAWL_BENCHMARK_PROFILE");
        if profile_mode.as_deref() == Ok("xvfb-1280x720") {
            builder = builder
                .with_head()
                .viewport(None)
                .window_size(1280, 720)
                .arg("disable-infobars")
                .arg("lang=en-US");
        } else if profile_mode.as_deref() == Ok("native-1280x800") {
            builder = builder
                .viewport(None)
                .window_size(1280, 800)
                .arg("lang=en-US");
        }
        // Explicit executable selection keeps parity runs on the same pinned browser.
        if let Some(executable) = std::env::var_os("BULKCRAWL_CHROME_EXECUTABLE") {
            builder = builder.chrome_executable(executable);
        }
        if options.stealth == Some(true) {
            builder = stealth::configure(builder, profile.path())?;
        }
        if options.network_policy.is_some() {
            builder = builder
                .arg("disable-quic")
                .arg(("force-webrtc-ip-handling-policy", "disable_non_proxied_udp"))
                .arg(("disable-features", "WebTransport"));
        }
        let config = builder.build().map_err(|message| anyhow!(message))?;
        let (browser, mut handler) = Browser::launch(config).await?;
        let events = tokio::spawn(async move { while let Some(Ok(_)) = handler.next().await {} });
        Ok(Self {
            browser,
            events,
            _profile: Some(profile),
            owned: true,
        })
    }

    async fn shutdown(&mut self) {
        if !self.owned {
            self.events.abort();
            return;
        }
        // Keep polling CDP until Chrome acknowledges the close, including after a
        // navigation failure. Bound shutdown separately from the navigation deadline.
        let shutdown = timeout(Duration::from_secs(2), async {
            self.browser.close().await?;
            self.browser.wait().await?;
            Ok::<(), anyhow::Error>(())
        })
        .await;
        if !matches!(shutdown, Ok(Ok(()))) {
            let _ = self.browser.kill().await;
        }
        self.events.abort();
    }
}

fn validate_options(options: &CrawlOptions) -> Result<()> {
    ensure!(
        options.pacing_min_ms <= options.pacing_max_ms && options.pacing_max_ms <= 60_000,
        "pacingMinMs and pacingMaxMs must satisfy 0 <= min <= max <= 60000"
    );
    ensure!(
        options.crawl_delay_ms <= 60_000,
        "crawlDelayMs must be between 0 and 60000"
    );
    ensure!(
        options.network_policy.is_none() || options.managed_browser.is_none(),
        "Guarded network policy requires crawler-managed Chrome"
    );
    ensure!(
        options.stealth != Some(true) || options.managed_browser.is_none(),
        "stealth requires crawler-managed Chrome; managedBrowser cannot be combined with stealth"
    );
    ensure!(
        options
            .wait_until
            .as_deref()
            .is_none_or(|v| matches!(v, "load" | "domcontentloaded" | "commit" | "networkidle")),
        "Unsupported waitUntil value"
    );
    proxy::validate(options.proxy.as_ref())?;

    ensure!(
        options
            .body_visibility_behavior
            .as_deref()
            .is_none_or(|s| ["warn", "error"].contains(&s)),
        "Invalid bodyVisibilityBehavior"
    );
    ensure!(
        options.timeout > 0 && options.timeout <= i32::MAX as u64,
        "Invalid timeout in milliseconds"
    );
    Ok(())
}

pub async fn crawl_url(url: &str, options: &CrawlOptions) -> Result<CrawlResult> {
    let batch = batch::CrawlBatch::start(vec![url.to_owned()], options.clone(), 1)?;
    let outcome = batch.next_result().await;
    let cleanup = batch.close().await;
    let result = outcome?.context("Crawl completed without a result")?;
    cleanup?;
    Ok(result)
}

/// Shared wire representation for the two native bindings.
pub async fn crawl_url_json(url: String, options: String) -> Result<String> {
    let options = serde_json::from_str(&options)?;
    Ok(serde_json::to_string(&crawl_url(&url, &options).await?)?)
}

pub mod client;

mod processing;

mod llms;

mod download;

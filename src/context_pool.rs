//! Reuse reset contexts for single-origin, ordinary pages within one crawl.
//! Complex pages keep the fresh-context path. Reuse starts with a fresh document.
use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use anyhow::{Result, ensure};
use base64::Engine;
use chromiumoxide::{
    Browser, Page,
    cdp::browser_protocol::{
        browser::{BrowserContextId, ResetPermissionsParams},
        dom_storage::{ClearParams as ClearSessionStorageParams, StorageId},
        emulation::{
            ScreenOrientation, ScreenOrientationType, SetDeviceMetricsOverrideParams,
            SetScriptExecutionDisabledParams,
        },
        fetch::{self, DisableParams as DisableFetchParams},
        network::{
            ClearBrowserCacheParams, EventRequestWillBeSent, EventRequestWillBeSentExtraInfo,
            EventResponseReceivedExtraInfo,
        },
        page::{EventFrameAttached, ResetNavigationHistoryParams},
        storage::{ClearCookiesParams, ClearDataForOriginParams},
        target::{
            CreateBrowserContextParams, CreateTargetParams, EventTargetCreated, GetTargetsParams,
            TargetId,
        },
    },
    handler::viewport::Viewport,
    listeners::EventStream,
};
use futures::{FutureExt, StreamExt};
use tokio::time::timeout;

const MAX_IDLE: usize = 4;
// Amortize renderer startup on long same-origin traversals. Only clean,
// fully reset tabs remain eligible, and never across crawl boundaries.
const MAX_USES: usize = 96;
const COLLECT_INTERVAL: usize = 16;
// Hot read tabs accumulate detached documents faster than Chrome trims
// them. Collect on every second reset, never while a page is loading.
const READ_COLLECT_INTERVAL: usize = 2;
const RESET_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Default)]
pub(crate) struct Pool(Mutex<Vec<CleanContext>>);

struct CleanContext {
    id: BrowserContextId,
    page: Page,
    origin: String,
    read_only: bool,
    uses: usize,
}

pub(crate) struct Checkout {
    context: CleanContext,
    frames: EventStream<EventFrameAttached>,
    requests: EventStream<EventRequestWillBeSent>,
    headers: EventStream<EventRequestWillBeSentExtraInfo>,
    responses: EventStream<EventResponseReceivedExtraInfo>,
    targets: EventStream<EventTargetCreated>,
}

pub(crate) fn origin(url: &str) -> Option<String> {
    let url = url::Url::parse(url).ok()?;
    (matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none())
    .then(|| url.origin().ascii_serialization())
}

fn authenticated(headers: &serde_json::Value) -> bool {
    headers.as_object().is_some_and(|headers| {
        headers.keys().any(|key| {
            key.eq_ignore_ascii_case("authorization")
                || key.eq_ignore_ascii_case("proxy-authorization")
        })
    })
}

// The pool keys idle tabs by origin and this mode. Keep native rendering
// for pixel output, instrumentation, and interactions.
pub(crate) fn plain_read(options: &crate::CrawlOptions) -> bool {
    !options.capture_console_messages
        && !options.capture_network_requests
        && !options.capture_mhtml
        && options.screenshot.is_none()
        && !options.pdf
        && !options.use_interactions
        && options.actions.is_empty()
        && options.virtual_scroll.is_none()
        && options.stealth != Some(true)
}

async fn new_page(browser: &Browser, id: &BrowserContextId, read_only: bool) -> Result<Page> {
    let params = CreateTargetParams::builder()
        .url("about:blank")
        .browser_context_id(id.clone())
        .build()
        .map_err(anyhow::Error::msg)?;
    if !read_only {
        return Ok(browser.new_page(params).await?);
    }
    let page = browser.new_read_page(params).await?;
    scale_read_surface(&page).await?;
    Ok(page)
}

pub(crate) async fn scale_read_surface(page: &Page) -> Result<()> {
    if std::env::var_os("BULKCRAWL_BENCHMARK_PROFILE").is_none() {
        // Text extraction never consumes the composited image. Scale only
        // that surface, preserving the normal CSS viewport, DPR and frames.
        // Apply once on the blank tab, before any site script can run.
        let viewport = Viewport::default();
        let metrics = SetDeviceMetricsOverrideParams::builder()
            .width(viewport.width)
            .height(viewport.height)
            .device_scale_factor(viewport.device_scale_factor.unwrap_or(1.0))
            .mobile(viewport.emulating_mobile)
            .screen_orientation(ScreenOrientation::new(
                ScreenOrientationType::PortraitPrimary,
                0,
            ))
            .scale(0.25)
            .build()
            .map_err(anyhow::Error::msg)?;
        page.execute(metrics).await?;
    }
    Ok(())
}

async fn dispose(browser: &Browser, count: &AtomicUsize, id: BrowserContextId) {
    // A failed/abandoned disposal leaves the count positive, forcing browser
    // retirement when the enclosing crawl releases its lease.
    if matches!(
        timeout(RESET_TIMEOUT, browser.dispose_browser_context(id)).await,
        Ok(Ok(()))
    ) {
        count.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Pool {
    pub async fn acquire(
        &self,
        browser: &Browser,
        count: &AtomicUsize,
        params: CreateBrowserContextParams,
        origin: String,
        read_only: bool,
    ) -> Result<Checkout> {
        let idle = {
            let mut idle = self.0.lock().unwrap();
            idle.iter()
                .rposition(|entry| entry.origin == origin && entry.read_only == read_only)
                .map(|index| idle.swap_remove(index))
        };
        let context = match idle {
            Some(context) => context,
            None => {
                count.fetch_add(1, Ordering::Relaxed);
                let id = browser.create_browser_context(params).await?;
                let page = new_page(browser, &id, read_only).await?;
                CleanContext {
                    id,
                    page,
                    origin,
                    read_only,
                    uses: 0,
                }
            }
        };
        // Start observing after our pristine page is initialized,
        // but before any site navigation. Chrome's own initial toolbar target
        // briefly has type "other" before becoming "browser_ui".
        let page = &context.page;
        let (targets, frames, requests, headers, responses) = tokio::try_join!(
            browser.event_listener::<EventTargetCreated>(),
            page.event_listener::<EventFrameAttached>(),
            page.event_listener::<EventRequestWillBeSent>(),
            page.event_listener::<EventRequestWillBeSentExtraInfo>(),
            page.event_listener::<EventResponseReceivedExtraInfo>(),
        )?;
        Ok(Checkout {
            context,
            frames,
            requests,
            headers,
            responses,
            targets,
        })
    }

    pub async fn release(
        &self,
        mut checkout: Checkout,
        browser: &Browser,
        count: &AtomicUsize,
        successful: bool,
    ) {
        let reusable = if successful && checkout.context.uses + 1 < MAX_USES {
            match timeout(RESET_TIMEOUT, checkout.reset(browser)).await {
                Ok(Ok(())) => true,
                failure => {
                    #[cfg(test)]
                    eprintln!("Context reset declined reuse: {failure:?}");
                    let _ = failure;
                    false
                }
            }
        } else {
            false
        };
        let id = checkout.context.id.clone();
        if reusable {
            checkout.context.uses += 1;
            let mut idle = self.0.lock().unwrap();
            if idle.len() < MAX_IDLE {
                idle.push(checkout.context);
                return;
            }
        }
        dispose(browser, count, id).await;
    }

    pub async fn close(&self, browser: &Browser, count: &AtomicUsize) {
        let idle = std::mem::take(&mut *self.0.lock().unwrap());
        futures::future::join_all(
            idle.into_iter()
                .map(|entry| dispose(browser, count, entry.id)),
        )
        .await;
    }
}

impl Checkout {
    pub fn page(&self) -> &Page {
        &self.context.page
    }

    fn check_events(&mut self, allowed: &[TargetId]) -> Result<()> {
        // No iframe means storage can only be first-party for this origin.
        // Otherwise partitioned storage and transient frames require disposal.
        ensure!(
            self.frames.next().now_or_never().flatten().is_none(),
            "Frame used this context"
        );
        while let Some(event) = self.requests.next().now_or_never().flatten() {
            ensure!(
                event.request.url == "about:blank"
                    || origin(&event.request.url).as_ref() == Some(&self.context.origin),
                "Cross-origin request"
            );
            ensure!(
                !authenticated(event.request.headers.inner()),
                "Authenticated request"
            );
        }
        while let Some(event) = self.headers.next().now_or_never().flatten() {
            ensure!(
                !authenticated(event.headers.inner()),
                "Authenticated request"
            );
        }
        while let Some(event) = self.responses.next().now_or_never().flatten() {
            ensure!(
                ![401, 407].contains(&event.status_code),
                "Authentication challenge"
            );
        }
        while let Some(event) = self.targets.next().now_or_never().flatten() {
            let target = &event.target_info;
            if target.browser_context_id.as_ref() == Some(&self.context.id) {
                // Tab wrappers and browser UI are Chrome-owned. Popup pages
                // and every worker still fail the allowed-ID check.
                ensure!(
                    matches!(target.r#type.as_str(), "tab" | "browser_ui")
                        || (target.r#type == "page" && allowed.contains(&target.target_id)),
                    "Auxiliary target: {}",
                    target.r#type
                );
            } else if target.browser_context_id.is_none() {
                ensure!(
                    matches!(target.r#type.as_str(), "browser" | "tab" | "page"),
                    "Unattributed worker"
                );
            }
        }
        Ok(())
    }

    async fn reset(&mut self, browser: &Browser) -> Result<()> {
        let old = self.context.page.target_id().clone();
        self.check_events(std::slice::from_ref(&old))?;
        // Stop page code before clearing sessionStorage, so unload callbacks
        // cannot write it back. Navigating away replaces the JS global, timers,
        // event handlers and DOM without allocating another tab/renderer.
        self.context
            .page
            .execute(SetScriptExecutionDisabledParams::new(true))
            .await?;
        self.context
            .page
            .execute(DisableFetchParams::default())
            .await?;
        // A same-origin, locally fulfilled empty document keeps the renderer
        // while replacing its JS world. No reset request reaches the website.
        let reset_url = format!(
            "{}/.bulkcrawl-reset-{:032x}",
            self.context.origin,
            rand::random::<u128>()
        );
        let mut paused = self
            .context
            .page
            .event_listener::<fetch::EventRequestPaused>()
            .await?;
        self.context
            .page
            .execute(
                fetch::EnableParams::builder()
                    .patterns(vec![fetch::RequestPattern {
                        url_pattern: Some(reset_url.clone()),
                        resource_type: Some(
                            chromiumoxide::cdp::browser_protocol::network::ResourceType::Document,
                        ),
                        request_stage: Some(fetch::RequestStage::Request),
                    }])
                    .build(),
            )
            .await?;
        tokio::try_join!(
            async {
                self.context
                    .page
                    .goto(&reset_url)
                    .await
                    .map(|_| ())
                    .map_err(anyhow::Error::from)
            },
            async {
                let event = paused
                    .next()
                    .await
                    .ok_or_else(|| anyhow::anyhow!("Reset interception ended"))?;
                ensure!(
                    event.request.url == reset_url,
                    "Unexpected reset navigation"
                );
                self.context
                    .page
                    .execute(
                        fetch::FulfillRequestParams::builder()
                            .request_id(event.request_id.clone())
                            .response_code(200)
                            .response_headers(vec![
                                fetch::HeaderEntry::new("Content-Type", "text/html"),
                                fetch::HeaderEntry::new("Cache-Control", "no-store"),
                            ])
                            .body(
                                base64::engine::general_purpose::STANDARD.encode(
                                    b"<!doctype html><html><head></head><body></body></html>",
                                ),
                            )
                            .build()
                            .map_err(anyhow::Error::msg)?,
                    )
                    .await?;
                Ok::<(), anyhow::Error>(())
            },
        )?;
        ensure!(
            self.context.page.url().await?.as_deref() == Some(reset_url.as_str()),
            "Reset navigation was replaced"
        );
        let allowed = [old];
        self.check_events(&allowed)?;
        // The empty document has committed with scripts disabled. Clear the
        // tab's session storage before the origin-wide sweep. History, cache,
        // permission and cookie resets do not depend on either storage call.
        let storage = StorageId::builder()
            .security_origin(self.context.origin.clone())
            .is_local_storage(false)
            .build()
            .map_err(anyhow::Error::msg)?;
        let page = &self.context.page;
        let cookies = ClearCookiesParams::builder()
            .browser_context_id(self.context.id.clone())
            .build();
        let permissions = ResetPermissionsParams::builder()
            .browser_context_id(self.context.id.clone())
            .build();
        tokio::try_join!(
            async {
                page.execute(ClearSessionStorageParams::new(storage))
                    .await?;
                page.execute(ClearDataForOriginParams::new(&self.context.origin, "all"))
                    .await
            },
            page.execute(DisableFetchParams::default()),
            page.execute(ResetNavigationHistoryParams::default()),
            page.execute(ClearBrowserCacheParams::default()),
            browser.execute(cookies),
            browser.execute(permissions),
            async {
                // Only collect on a verified empty document between visits.
                // Reclaim detached pages without retiring the renderer early.
                let interval = if self.context.read_only {
                    READ_COLLECT_INTERVAL
                } else {
                    COLLECT_INTERVAL
                };
                if (self.context.uses + 1).is_multiple_of(interval) {
                    use chromiumoxide::cdp::js_protocol::heap_profiler::CollectGarbageParams;
                    page.execute(CollectGarbageParams::default()).await?;
                }
                Ok::<_, chromiumoxide::error::CdpError>(())
            },
        )?;
        // Never re-enable scripts on a context with an incomplete reset.
        page.execute(SetScriptExecutionDisabledParams::new(false))
            .await?;
        let (_, targets) = tokio::try_join!(
            crate::actions::evaluate(page, "window.name = ''; true".into()),
            async {
                Ok::<_, anyhow::Error>(
                    browser
                        .execute(GetTargetsParams::default())
                        .await?
                        .result
                        .target_infos,
                )
            },
        )?;
        ensure!(
            targets
                .iter()
                .filter(|target| target.browser_context_id.as_ref() == Some(&self.context.id))
                .all(
                    |target| matches!(target.r#type.as_str(), "tab" | "browser_ui")
                        || (target.r#type == "page"
                            && target.target_id == *self.context.page.target_id())
                ),
            "Target survived reset"
        );
        self.check_events(&allowed)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn visual_and_instrumented_pages_keep_full_rendering() {
        let defaults: crate::CrawlOptions = serde_json::from_str("{}").unwrap();
        assert!(plain_read(&defaults));
        for request in [
            r#"{"screenshot":"screenshot"}"#,
            r#"{"screenshot":"fullPageScreenshot"}"#,
            r#"{"pdf":true}"#,
            r#"{"captureMhtml":true}"#,
            r#"{"useInteractions":true}"#,
            r#"{"captureNetworkRequests":true}"#,
            r#"{"captureConsoleMessages":true}"#,
            r#"{"stealth":true}"#,
        ] {
            let options = serde_json::from_str(request).unwrap();
            assert!(!plain_read(&options), "{request}");
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a working Chrome executable"]
    async fn chrome_context_reset_and_discard() -> Result<()> {
        check_context_reset(None).await
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires a working Chrome executable"]
    async fn guarded_chrome_context_reset_and_discard() -> Result<()> {
        check_context_reset(Some(bulkcrawl_core::network::Policy::Local)).await
    }

    #[tokio::test]
    #[ignore = "requires a working Chrome executable"]
    async fn stealth_page_rendering_without_address_bar_popups() -> Result<()> {
        let options: crate::CrawlOptions =
            serde_json::from_str(r#"{"timeout":10000,"stealth":true}"#)?;
        let mut session = crate::BrowserSession::launch(Duration::from_secs(10), &options).await?;
        let outcome = async {
            let id = session
                .browser
                .create_browser_context(CreateBrowserContextParams::default())
                .await?;
            let page = new_page(&session.browser, &id, false).await?;
            page.goto("data:text/html,<html><body>Rendering fixture</body></html>")
                .await?;
            check_page_rendering(&session.browser, &page).await?;
            session.browser.dispose_browser_context(id).await?;
            Ok(())
        }
        .await;
        session.shutdown().await;
        outcome
    }

    async fn check_page_rendering(browser: &Browser, page: &Page) -> Result<()> {
        let rendering = crate::actions::evaluate(page, r#"(async()=>{
            await new Promise(requestAnimationFrame);
            const canvas=document.createElement('canvas'), ctx=canvas.getContext('2d');
            ctx.fillStyle='rgb(12,34,56)';ctx.fillRect(0,0,1,1);
            return {visible:document.visibilityState,hidden:document.hidden,focus:document.hasFocus(),pixel:[...ctx.getImageData(0,0,1,1).data]};
        })()"#.into()).await?;
        assert_eq!(
            rendering,
            serde_json::json!({"visible":"visible","hidden":false,"focus":true,"pixel":[12,34,56,255]}),
            "crawl tabs must keep normal visibility, animation frames and canvas rendering"
        );
        let targets = browser
            .execute(GetTargetsParams::default())
            .await?
            .result
            .target_infos;
        assert!(
            targets
                .iter()
                .all(|target| !target.url.starts_with("chrome://omnibox-popup.top-chrome/")),
            "owned crawl windows must not preload address-bar popup documents"
        );
        Ok(())
    }

    async fn check_read_viewport(page: &Page) -> Result<()> {
        // A tab can report "visible" even when frame callbacks are stalled.
        // Require an actual layout update and an observation of the new element.
        let progress = timeout(
            Duration::from_secs(3),
            crate::actions::evaluate(
                page,
                r#"new Promise(resolve => {
                const el = document.createElement('div');
                el.style.cssText = 'position:fixed;right:0;bottom:0;width:24px;height:24px';
                document.body.append(el);
                const observer = new IntersectionObserver(entries => {
                    if (entries.some(entry => entry.isIntersecting)) {
                        observer.disconnect();
                        requestAnimationFrame(() => {
                            el.textContent = 'ready';
                            resolve([document.visibilityState, el.innerText, el.offsetHeight,
                                innerWidth, innerHeight, devicePixelRatio,
                                visualViewport.width, visualViewport.height, visualViewport.scale,
                                document.elementFromPoint(innerWidth-1,innerHeight-1) === el]);
                        });
                    }
                });
                requestAnimationFrame(() => observer.observe(el));
            })"#
                .into(),
            ),
        )
        .await??;
        assert_eq!(
            progress,
            serde_json::json!(["visible", "ready", 24, 800, 600, 1, 800, 600, 1, true])
        );
        Ok(())
    }

    async fn check_context_reset(policy: Option<bulkcrawl_core::network::Policy>) -> Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let fixture = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut request = [0; 4096];
                    let _ = socket.read(&mut request).await;
                    // Avoid a background favicon request racing the storage reset.
                    let body = r#"<html><head><link rel="icon" href="data:,"></head><body><p>Context fixture</p></body></html>"#;
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = socket.write_all(response.as_bytes()).await;
                });
            }
        });
        let origin = format!("http://{address}");
        let mut options: crate::CrawlOptions = serde_json::from_str(r#"{"timeout":10000}"#)?;
        options.network_policy = policy;
        let proxy = crate::proxy::BrowserProxy::guarded(None, policy).await?;
        let mut session = crate::BrowserSession::launch(Duration::from_secs(10), &options).await?;
        let count = AtomicUsize::new(0);
        let pool = Pool::default();
        let mut params = proxy.context();
        params.dispose_on_detach = Some(true);
        let outcome: Result<()> = async {
            assert!(session.browser.execute(GetTargetsParams::default()).await?.result.target_infos.iter().all(|target| target.r#type != "page"), "an owned browser must not create an unused startup page");
            let first = pool.acquire(&session.browser, &count, params.clone(), origin.clone(), true).await?;
            let id = first.context.id.clone();
            let page_id = first.page().target_id().clone();
            let window = session.browser.execute(chromiumoxide::cdp::browser_protocol::browser::GetWindowForTargetParams::builder().target_id(page_id.clone()).build()).await?.result.window_id;
            first.page().goto(&origin).await?;
            check_page_rendering(&session.browser, first.page()).await?;
            crate::actions::evaluate(first.page(), r#"(async()=>{
                document.cookie='sentinel=one; path=/'; localStorage.sentinel='one'; sessionStorage.sentinel='one'; window.name='one'; window.isolationMarker=true;
                addEventListener('pagehide',()=>{sessionStorage.sentinel='late';document.cookie='late=one; path=/'});
                await new Promise((resolve,reject)=>{const r=indexedDB.open('sentinel',1);r.onupgradeneeded=()=>r.result.createObjectStore('data');r.onsuccess=()=>{r.result.close();resolve()};r.onerror=()=>reject(r.error)});
                await (await caches.open('sentinel')).put('/cached',new Response('one'));
                return true;
            })()"#.into()).await?;
            pool.release(first, &session.browser, &count, true).await;
            let mut next = pool.acquire(&session.browser, &count, params.clone(), origin.clone(), true).await?;
            assert_eq!(next.context.id, id, "clean context must actually be reused");
            assert_eq!(next.page().target_id(), &page_id, "reuse the tab transport");
            let next_window = session.browser.execute(chromiumoxide::cdp::browser_protocol::browser::GetWindowForTargetParams::builder().target_id(next.page().target_id().clone()).build()).await?.result.window_id;
            assert_eq!(next_window, window, "replacement pages must retain the Chrome window");
            next.page().goto(&origin).await?;
            check_read_viewport(next.page()).await?;
            let state = crate::actions::evaluate(next.page(), r#"(async()=>({cookie:document.cookie,local:localStorage.length,session:sessionStorage.length,name:window.name,global:Object.hasOwn(window,'isolationMarker'),databases:(await indexedDB.databases()).length,caches:(await caches.keys()).length}))()"#.into()).await?;
            assert_eq!(state, serde_json::json!({"cookie":"","local":0,"session":0,"name":"","global":false,"databases":0,"caches":0}));
            // Cross both boundaries without running an entire 96-page crawl.
            next.context.uses = READ_COLLECT_INTERVAL - 1;
            pool.release(next, &session.browser, &count, true).await;
            let mut collected = pool.acquire(&session.browser, &count, params.clone(), origin.clone(), true).await?;
            assert_eq!(collected.page().target_id(), &page_id);
            collected.page().goto(&origin).await?;
            check_read_viewport(collected.page()).await?;
            check_page_rendering(&session.browser, collected.page()).await?;
            collected.context.uses = MAX_USES - 1;
            pool.release(collected, &session.browser, &count, true).await;
            assert!(pool.0.lock().unwrap().is_empty(), "retire the tab at its limit");

            // Even short-lived frames and workers require full disposal. Failed
            // crawls and cross-origin activity cannot enter the idle pool either.
            let cross = format!("fetch('http://localhost:{}/').catch(()=>null)", address.port());
            for (script, successful) in [
                ("(async()=>{const f=document.createElement('iframe');f.srcdoc='<p>frame</p>';document.body.append(f);await new Promise(r=>f.onload=r);f.remove()})()", true),
                ("(async()=>{window.worker=new Worker(URL.createObjectURL(new Blob(['postMessage(1)'],{type:'text/javascript'})));await new Promise(r=>worker.onmessage=r)})()", true),
                (cross.as_str(), true),
                ("fetch('/auth',{headers:{authorization:'Bearer fixture'}}).then(()=>true)", true),
                ("true", false),
            ] {
                let active = pool.acquire(&session.browser, &count, params.clone(), origin.clone(), true).await?;
                let old = active.context.id.clone();
                active.page().goto(&origin).await?;
                crate::actions::evaluate(active.page(), script.into()).await?;
                pool.release(active, &session.browser, &count, successful).await;
                let clean = pool.acquire(&session.browser, &count, params.clone(), origin.clone(), true).await?;
                assert_ne!(clean.context.id, old, "complex/failed page must be discarded: {script}");
                pool.release(clean, &session.browser, &count, false).await;
            }
            pool.close(&session.browser, &count).await;
            assert_eq!(count.load(Ordering::Relaxed), 0, "all contexts must be disposed");
            Ok(())
        }.await;
        session.shutdown().await;
        fixture.abort();
        outcome
    }
}

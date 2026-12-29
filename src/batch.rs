use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use anyhow::{Result, ensure};
use chromiumoxide::cdp::browser_protocol::target::CreateTargetParams;
use tokio::sync::{Mutex, mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::timeout_at;

use super::{CrawlOptions, CrawlResult, pool::Lease, validate_options, validate_url};

// Renderer resets clear page state, but Chromium also keeps process-wide
// allocations. Bound the life of an owned browser in long batch traversals.
// The read guard spans checkout, capture and disposal. A queued writer waits
// for all in-flight visits before closing any contexts or the process.
pub(super) const BROWSER_VISITS: usize = 384;

#[derive(Default)]
struct BrowserSlot {
    session: tokio::sync::RwLock<tokio::sync::OnceCell<Arc<Lease>>>,
    visits: AtomicUsize,
}

impl BrowserSlot {
    async fn checkout(
        &self,
        contexts: &super::context_pool::Pool,
        rotate: bool,
    ) -> tokio::sync::RwLockReadGuard<'_, tokio::sync::OnceCell<Arc<Lease>>> {
        loop {
            let slot = self.session.read().await;
            if !rotate || self.visits.fetch_add(1, Ordering::Relaxed) < BROWSER_VISITS {
                return slot;
            }
            drop(slot);
            let mut slot = self.session.write().await;
            // Another waiting writer might have already replaced this browser.
            if self.exhausted() {
                self.visits.store(0, Ordering::Relaxed);
                if let Some(mut old) = slot.take().and_then(Arc::into_inner) {
                    contexts.close(&old.session.browser, &old.contexts).await;
                    old.session.shutdown().await;
                }
            }
        }
    }

    fn exhausted(&self) -> bool {
        self.visits.load(Ordering::Relaxed) >= BROWSER_VISITS
    }

    async fn release(self, contexts: super::context_pool::Pool) {
        // Only the final owner may park or close the browser. Shared
        // one-page visits have no pooled contexts to reset here.
        if let Some(session) = self
            .session
            .into_inner()
            .into_inner()
            .and_then(Arc::into_inner)
        {
            contexts
                .close(&session.session.browser, &session.contexts)
                .await;
            session.release().await;
        }
    }
}

// An ordinary batch owns this scope directly. A deep traversal retains one
// reference across levels, so closing a level cannot shut down its browser.
#[derive(Default)]
struct CrawlBrowser {
    direct: std::sync::OnceLock<Option<bulkcrawl_core::http::DirectClient>>,
    rules: std::sync::OnceLock<Arc<bulkcrawl_core::robots::CrawlPolicy>>,
    limiter: std::sync::OnceLock<Arc<super::rate_limit::Limiter>>,
    // Keep the guarded transport alive for the entire crawl, including idle
    // contexts between breadth-first levels. Contexts retain this proxy address.
    proxy: tokio::sync::OnceCell<super::proxy::BrowserProxy>,
    session: BrowserSlot,
    created: tokio::sync::OnceCell<()>,
    contexts: super::context_pool::Pool,
    stealth_session: BrowserSlot,
    stealth_created: tokio::sync::OnceCell<()>,
    stealth_contexts: super::context_pool::Pool,
    reuse_contexts: bool,
    more_levels: AtomicBool,
}

impl CrawlBrowser {
    async fn release(self: Arc<Self>) {
        if let Some(scope) = Arc::into_inner(self) {
            scope.session.release(scope.contexts).await;
            scope.stealth_session.release(scope.stealth_contexts).await;
        }
    }
}

pub struct CrawlBatch {
    results: Mutex<mpsc::Receiver<CrawlResult>>,
    stop: watch::Sender<bool>,
    task: Mutex<Option<JoinHandle<Result<()>>>>,
}

// Keep URL validation, pacing and memory admission identical across both
// scheduling strategies. A critical snapshot after pacing means requeue.
async fn admit_request(
    url: &str,
    options: &CrawlOptions,
    gate: &super::memory::Gate,
    limiter: &super::rate_limit::Limiter,
    concurrency: usize,
) -> Result<bool> {
    if let Some(policy) = options.network_policy {
        let target = policy.check_url(url)?;
        ensure!(
            matches!(target.scheme(), "http" | "https"),
            "Expected an HTTP(S) URL"
        );
    } else {
        validate_url(url)?;
    }
    gate.admit().await?;
    limiter.wait(url, concurrency).await;
    Ok(!gate.critical())
}

fn finish_response(
    url: &str,
    timeout: u64,
    task_id: Option<u64>,
    limiter: &super::rate_limit::Limiter,
    response: Result<crate::CrawlData>,
) -> Result<crate::CrawlData> {
    let data = response.map_err(|error| {
        if error.to_string().starts_with("Crawl timed out") {
            anyhow::anyhow!(
                "Task {} timed out after {}ms",
                task_id.unwrap_or(1),
                timeout
            )
        } else {
            error
        }
    })?;
    if !limiter.finish(url, data.status) && data.access_block.is_none() {
        anyhow::bail!(
            "Rate limit retry count exceeded for domain {}",
            url::Url::parse(url)
                .ok()
                .and_then(|u| u.host_str().map(str::to_owned))
                .unwrap_or_default()
        );
    }
    Ok(data)
}

impl CrawlBatch {
    pub fn start(urls: Vec<String>, options: CrawlOptions, concurrency: usize) -> Result<Self> {
        Self::start_hooked(urls, options, concurrency, None)
    }

    pub fn start_hooked(
        urls: Vec<String>,
        options: CrawlOptions,
        concurrency: usize,
        hub: Option<std::sync::Arc<super::hooks::HookSession>>,
    ) -> Result<Self> {
        let scope = Arc::new(CrawlBrowser {
            reuse_contexts: urls.len() > 1,
            ..Default::default()
        });
        Self::start_level(urls, options, concurrency, hub, scope)
    }

    fn start_level(
        urls: Vec<String>,
        mut options: CrawlOptions,
        concurrency: usize,
        hub: Option<Arc<super::hooks::HookSession>>,
        scope: Arc<CrawlBrowser>,
    ) -> Result<Self> {
        // HTTP-only calls must override a browser-first client default.
        options.use_http |= options.http_only;
        validate_options(&options)?;
        if options.respect_robots_txt || options.crawl_delay_ms > 0 {
            options.request_rules = Some(
                scope
                    .rules
                    .get_or_init(|| {
                        Arc::new(bulkcrawl_core::robots::CrawlPolicy::new(
                            options.respect_robots_txt,
                            options.crawl_delay_ms,
                        ))
                    })
                    .clone(),
            );
            if options.respect_robots_txt {
                if let Some((_, agent)) = options
                    .headers
                    .iter()
                    .find(|(key, _)| key.eq_ignore_ascii_case("user-agent"))
                {
                    options.user_agent = Some(agent.clone());
                }
                options
                    .user_agent
                    .get_or_insert_with(|| "Bulkcrawl/0.1".into());
                options
                    .headers
                    .retain(|key, _| !key.eq_ignore_ascii_case("user-agent"));
            }
        }
        let proxy_list = super::proxy_env::from_env(&options)?;
        let stealth_fallback = options.stealth != Some(false)
            && !options.http_only
            && !options.defer_challenge_to_proxy
            && options.managed_browser.is_none();
        if !proxy_list.is_empty() || stealth_fallback {
            options.defer_challenge_to_proxy = true;
            if !options.use_http {
                options.use_llms_txt = false;
            }
        }
        let memory: super::memory::Config = options
            .memory
            .clone()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        memory.validate()?;
        let concurrency = concurrency.min(memory.max_session_permit);
        let scheduling = super::client::scheduling(options.client_id, memory.max_session_permit);
        let fairness = memory.fairness_timeout;
        let gate = super::memory::Gate::new(memory)?;
        let task_ids = super::client::counter(options.client_id);
        ensure!(concurrency > 0, "Concurrency must be positive");
        let (stop, mut stopping) = watch::channel(false);
        // Keep a small, bounded hand-off for HTTP bursts. Large browser
        // captures still use a single slot.
        let (sender, results) = mpsc::channel(if options.http_only {
            concurrency.min(8)
        } else {
            1
        });
        let task = tokio::spawn(async move {
            if urls.is_empty() {
                return Ok(());
            }
            // Keep pacing/backoff across deep-crawl levels, just like a shared
            // Crawl4AI dispatcher. Each ordinary batch gets its own scope.
            let limiter = scope
                .limiter
                .get_or_init(|| {
                    Arc::new(super::rate_limit::Limiter::new(
                        options.pacing_min_ms,
                        options.pacing_max_ms,
                    ))
                })
                .clone();
            limiter.begin_level();
            if scope.reuse_contexts
                && options.http_only
                && options.use_http
                && !options.use_llms_txt
                && hub.is_none()
                && let Some(client) = scope
                    .direct
                    .get_or_init(|| {
                        bulkcrawl_core::http::DirectClient::new(&options, concurrency).ok()
                    })
                    .clone()
            {
                let config =
                    Arc::new((client, options, limiter, task_ids, scheduling, gate.clone()));
                let execute = move |url: String| {
                    let config = config.clone();
                    async move {
                        let (client, options, limiter, task_ids, scheduling, gate) =
                            config.as_ref();
                        let _permit = scheduling
                            .permits
                            .acquire()
                            .await
                            .expect("client semaphore remains open");
                        let mut task_id = None;
                        let response =
                            match admit_request(&url, options, gate, limiter, concurrency).await {
                                Ok(false) => return None,
                                Err(error) => Err(error),
                                Ok(true) => {
                                    task_id = Some(task_ids.fetch_add(1, Ordering::Relaxed));
                                    super::http_probe::direct(client, &url, options).await
                                }
                            };
                        let response =
                            finish_response(&url, options.timeout, task_id, limiter, response);
                        let mut result =
                            CrawlResult::from_response(&url, response.map_err(|e| e.to_string()));
                        if options.chunking.is_some() || options.extraction.is_some() {
                            crate::processing::apply(&mut result, options, None).await;
                        }
                        Some(result)
                    }
                };
                let drain = super::scheduler::run_workers(
                    urls,
                    concurrency,
                    fairness,
                    gate.clone(),
                    execute,
                    sender,
                );
                return tokio::select! { biased; result=gate.monitor()=>result, _ = stopping.changed() => Ok(()), result=drain=>result };
            }
            let proxy = scope
                .proxy
                .get_or_try_init(|| {
                    super::proxy::BrowserProxy::guarded(
                        options.proxy.as_ref(),
                        options.network_policy,
                    )
                })
                .await?;
            options.transport_proxy = proxy.transport(options.network_policy);
            let more_levels = scope.more_levels.load(Ordering::Relaxed);
            let queued = AtomicUsize::new(urls.len());
            let outcome;
            {
                let mut context_params = proxy.context();
                // Also discard in-flight contexts if cancellation drops a page
                // future before its explicit disposal, including on managed CDP.
                context_params.dispose_on_detach = Some(true);
                let execute = |url: String| {
                    let queued = &queued;
                    queued.fetch_sub(1, Ordering::Relaxed);
                    let scheduling = &scheduling;
                    let task_ids = &task_ids;
                    let gate = &gate;
                    let limiter = &limiter;
                    let hub = hub.clone();
                    let browsers = &scope;
                    let reuse_contexts = scope.reuse_contexts;
                    let options = &options;
                    let proxy_list = &proxy_list;
                    let context_params = context_params.clone();
                    async move {
                        let _permit = scheduling
                            .permits
                            .acquire()
                            .await
                            .expect("client semaphore remains open");
                        let base_options = options;
                        let mut retry_options = None;
                        let mut retry_proxy: Option<super::proxy::BrowserProxy> = None;
                        loop {
                            let options = retry_options.as_ref().unwrap_or(base_options);
                            let (session, browser_hook, context_pool) =
                                if options.stealth == Some(true) {
                                    (
                                        &browsers.stealth_session,
                                        &browsers.stealth_created,
                                        &browsers.stealth_contexts,
                                    )
                                } else {
                                    (&browsers.session, &browsers.created, &browsers.contexts)
                                };
                            let mut context_params = retry_proxy
                                .as_ref()
                                .map(|proxy| proxy.context())
                                .unwrap_or_else(|| context_params.clone());
                            context_params.dispose_on_detach = Some(true);
                            let mut requeued = false;
                            let mut page_created = false;
                            let mut task_id = None;
                            let mut publisher_markdown = None;
                            let response = async {
                                    let parallelism = if retry_options.is_some() {1} else {concurrency};
                                    if !admit_request(&url,options,gate,limiter,parallelism).await? {
                                        requeued = true;
                                        anyhow::bail!("Requeued due to critical memory pressure");
                                    }
                                    task_id=Some(task_ids.fetch_add(1,std::sync::atomic::Ordering::Relaxed));
                                    publisher_markdown = super::llms::probe(&url, options, &scheduling.http).await;
                                    if let Some((text_url, response)) = &publisher_markdown
                                        && (response.status == 429 || bulkcrawl_core::llms::shortcut(options))
                                    {
                                        return Ok(bulkcrawl_core::llms::direct(&url, text_url, response));
                                    }
                                    if let Some(data) = super::http_probe::probe(&url,options,&scheduling.http).await? {return Ok(data);}
                                    ensure!(!options.http_only, "HTTP-only crawl cannot start a browser");
                                    // The browser future owns large CDP state. Allocate it
                                    // only if the HTTP probe actually requests a browser.
                                    Box::pin(async {
                                    // Overlap DNS and TCP setup with browser preparation for
                                    // a single direct navigation, after admission and pacing.
                                    if !reuse_contexts && retry_options.is_none() && hub.is_none()
                                        && options.request_rules.is_none() && options.managed_browser.is_none()
                                        && let Some(pending) = &proxy.preconnect
                                    {
                                        pending.prepare(&url);
                                    }
                                    let warm = !reuse_contexts && retry_options.is_none() && hub.is_none()
                                        && super::pool::can_share_read(options);
                                    let rotate = reuse_contexts && hub.is_none() && options.managed_browser.is_none()
                                        && !options.use_interactions && options.proxy.is_none() && retry_options.is_none();
                                    let slot = session.checkout(context_pool, rotate).await;
                                    let lease = slot.get_or_try_init(|| async {
                                        if warm {
                                            return Lease::shared(options, &scheduling.pool).await;
                                        }
                                        let mut session = Lease::acquire(options, &scheduling.pool, false).await?;
                                        if let Some(hub) = &hub
                                            && let Err(err) = hub.prime_browser(&session.session.browser).await
                                        {
                                            session.session.shutdown().await;
                                            return Err(err);
                                        }
                                        Ok::<_, anyhow::Error>(Arc::new(session))
                                    }).await?;
                                    let browser=&lease.session.browser;
                                    // The base guard lives as long as this pool. A fallback
                                    // relay belongs to one attempt and must never be pooled.
                                    let reusable_origin = (reuse_contexts && hub.is_none() && retry_proxy.is_none() && options.proxy.is_none() && options.managed_browser.is_none() && !options.use_interactions)
                                        .then(|| super::context_pool::origin(&url)).flatten();
                                    if let Some(origin) = reusable_origin {
                                        let read_only = super::context_pool::plain_read(options);
                                        let checkout = context_pool.acquire(browser, &lease.contexts, context_params, origin, read_only).await?;
                                        page_created = true;
                                        let deadline = tokio::time::Instant::now() + Duration::from_millis(options.timeout);
                                        let result = timeout_at(deadline,
                                            super::read_page_hooked(checkout.page(), &url, options, None, deadline, None)).await;
                                        // Dispose the last contexts directly when no future
                                        // page can use them. Only reset contexts we may pool.
                                        let needed = !session.exhausted() && (more_levels || queued.load(Ordering::Relaxed) > 0);
                                        let reusable = needed && matches!(&result, Ok(Ok(data)) if data.status < 400 && data.access_block.is_none()
                                            && data.response_headers.as_ref().is_none_or(|headers| !["cross-origin-opener-policy", "cross-origin-embedder-policy", "origin-agent-cluster"].iter().any(|name| headers.contains_key(*name))));
                                        context_pool.release(checkout, browser, &lease.contexts, reusable).await;
                                        return result.map_err(|_| anyhow::anyhow!("Crawl timed out"))?;
                                    }
                                    lease.contexts.fetch_add(1,std::sync::atomic::Ordering::Relaxed);
                                    // A retry may share the lease but uses its own transport.
                                    let prepare = warm && lease.may_prepare_tab();
                                    let (ctx, blank, _relay) = if warm && let Some(spare) = lease.take_blank() {
                                        let relay = proxy.activate_reserved(spare.socket)?;
                                        (spare.id, Some(spare.page), relay)
                                    } else {
                                        (browser.create_browser_context(context_params).await?, None, None)
                                    };
                                    let _context_scope=hub.as_ref().map(|hub|hub.scope_context(ctx.as_ref()));
                                    let lifecycle = serde_json::json!({"browser":{"backend":"chromiumoxide"},"context":{"id":ctx.as_ref()}});
                                    let target = CreateTargetParams::builder()
                                        .url("about:blank")
                                        .browser_context_id(ctx.clone())
                                        .build();
                                    let deadline = tokio::time::Instant::now() + Duration::from_millis(options.timeout);
                                    let release = tokio::sync::Notify::new();
                                    let active = std::sync::OnceLock::new();
                                    let page = async {
                                        let target = target.map_err(|e| anyhow::anyhow!(e))?;
                                        browser_hook.get_or_init(|| async {
                                            super::hooks::fire_scoped(hub.as_ref(), "onBrowserCreated", None, browser, Some(ctx.as_ref()), lifecycle.clone(), options.timeout).await;
                                        }).await;
                                        super::hooks::fire_scoped(hub.as_ref(), "onContextCreated", None, browser, Some(ctx.as_ref()), lifecycle.clone(), options.timeout).await;
                                        let page = if let Some(blank) = blank {
                                            blank
                                        } else if warm {
                                            browser.new_read_page(target).await?
                                        } else {
                                            browser.new_page(target).await?
                                        };
                                        if warm && super::context_pool::plain_read(options) {
                                            super::context_pool::scale_read_surface(&page).await?;
                                        }
                                        if prepare { let _ = active.set(page.clone()); }
                                        let _scope=hub.as_ref().map(|hub|hub.scope_page(&page,ctx.as_ref()));
                                        if let Some(hub)=&hub {hub.prepare_page(&page,ctx.as_ref()).await?;}
                                        page_created = true;
                                        super::hooks::fire_scoped(hub.as_ref(), "onPageCreated", Some(&page), browser, Some(ctx.as_ref()), lifecycle, options.timeout).await;
                                        super::read_page_hooked(&page, &url, options, hub.as_ref(), deadline, Some(&release)).await
                                    };
                                    // Only single-use contexts can close during extraction.
                                    // Always await disposal, even on a timeout or setup error.
                                    let visit = async { tokio::join!(
                                        async {
                                            let result = timeout_at(deadline, page).await;
                                            release.notify_one();
                                            result
                                        },
                                        async {
                                            release.notified().await;
                                            browser.dispose_browser_context(ctx.clone()).await
                                        }
                                    ) };
                                    let (result, cleanup) = if prepare {
                                        lease.prepare_during(visit, &active, gate).await
                                    } else {
                                        visit.await
                                    };
                                    cleanup?;
                                    lease.contexts.fetch_sub(1,std::sync::atomic::Ordering::Relaxed);
                                    result.map_err(|_| anyhow::anyhow!("Crawl timed out"))?
                                    }).await
                                }
                                .await;
                            if requeued {
                                queued.fetch_add(1, Ordering::Relaxed);
                                return None;
                            }
                            let response = response.map(|mut data| {
                                if let Some((text_url, response)) = &publisher_markdown {
                                    bulkcrawl_core::llms::apply(&mut data, text_url, response);
                                }
                                data
                            });
                            let response =
                                finish_response(&url, options.timeout, task_id, limiter, response);
                            if !page_created && let Err(error) = &response {
                                super::hooks::fire(hub.as_ref(), "onError", None, serde_json::json!({"url":url,"options":options,"error":{"message":error.to_string()}}), options.timeout).await;
                            }
                            if let Some((_, response)) = &publisher_markdown
                                && response.status == 429
                            {
                                return Some(CrawlResult::llms_rate_limited(
                                    url,
                                    response.headers.clone(),
                                ));
                            }
                            let mut result = CrawlResult::from_response(
                                &url,
                                response.map_err(|e| e.to_string()),
                            );
                            let upgrade_stealth = stealth_fallback
                                && (options.stealth != Some(true)
                                    || result
                                        .data
                                        .as_ref()
                                        .is_some_and(|data| data.fetch_mode == "http"));
                            if retry_options.is_none()
                                && (!proxy_list.is_empty() || upgrade_stealth)
                                && super::proxy_env::can_retry(&result)
                            {
                                let mut next = options.clone();
                                if !proxy_list.is_empty() {
                                    next.proxy = Some(
                                        super::proxy_env::select(
                                            proxy_list,
                                            &url,
                                            options.client_id,
                                        )
                                        .clone(),
                                    );
                                }
                                if upgrade_stealth {
                                    next.stealth = Some(true);
                                }
                                next.use_http = false;
                                next.use_llms_txt = false;
                                next.defer_challenge_to_proxy = false;
                                match super::proxy::BrowserProxy::guarded(
                                    next.proxy.as_ref(),
                                    next.network_policy,
                                )
                                .await
                                {
                                    Ok(proxy) => {
                                        next.transport_proxy = proxy.transport(next.network_policy);
                                        retry_proxy = Some(proxy);
                                    }
                                    Err(_) => {
                                        return Some(CrawlResult::from_response(
                                            &url,
                                            Err("Failed to initialize proxy fallback".into()),
                                        ));
                                    }
                                }
                                retry_options = Some(next);
                                continue;
                            }
                            if options.chunking.is_some() || options.extraction.is_some() {
                                crate::processing::apply(&mut result, options, hub.as_ref()).await;
                            }
                            return Some(result);
                        }
                    }
                };
                let drain = super::scheduler::run(
                    urls,
                    concurrency,
                    fairness,
                    gate.clone(),
                    execute,
                    sender,
                );
                outcome = tokio::select! { biased; result=gate.monitor()=>result, _ = stopping.changed() => Ok(()), result = drain => result };
            }
            scope.release().await;
            outcome
        });
        Ok(Self {
            results: Mutex::new(results),
            stop,
            task: Mutex::new(Some(task)),
        })
    }

    pub fn start_deep(root: String, options: bulkcrawl_core::deep::DeepOptions) -> Result<Self> {
        Self::start_deep_with(root, options, |urls, opts, concurrency, scope| {
            Self::start_level(urls, opts, concurrency, None, scope)
        })
    }

    pub fn start_deep_hooked(
        root: String,
        options: bulkcrawl_core::deep::DeepOptions,
        hub: std::sync::Arc<super::hooks::HookSession>,
    ) -> Result<Self> {
        let callbacks = hub.clone();
        Self::start_deep_with_callbacks(
            root,
            options,
            move |urls, opts, concurrency, scope| {
                Self::start_level(urls, opts, concurrency, Some(hub.clone()), scope)
            },
            Some(callbacks),
        )
    }

    fn start_deep_with(
        root: String,
        options: bulkcrawl_core::deep::DeepOptions,
        launch: impl FnMut(Vec<String>, CrawlOptions, usize, Arc<CrawlBrowser>) -> Result<Self>
        + Send
        + 'static,
    ) -> Result<Self> {
        Self::start_deep_with_callbacks(root, options, launch, None)
    }

    fn start_deep_with_callbacks(
        root: String,
        options: bulkcrawl_core::deep::DeepOptions,
        mut launch: impl FnMut(Vec<String>, CrawlOptions, usize, Arc<CrawlBrowser>) -> Result<Self>
        + Send
        + 'static,
        callbacks: Option<std::sync::Arc<super::hooks::HookSession>>,
    ) -> Result<Self> {
        ensure!(
            options.crawl_options.is_object(),
            "crawlOptions must be an object"
        );
        // Invalid sources must fail before discovery's network-error fallback to the root.
        if let Some(sources) = options
            .seed_options
            .as_ref()
            .and_then(|seed| seed.get("sources"))
            .and_then(serde_json::Value::as_array)
        {
            for source in sources {
                bulkcrawl_core::seed::validate_source(source.as_str().unwrap_or_default())?;
            }
        }
        let mut frontier = bulkcrawl_core::deep::Frontier::new(&root, &[], options.clone());
        let mut crawl = frontier.crawl_options();
        let concurrency = crawl
            .as_object_mut()
            .unwrap()
            .remove("concurrency")
            .map(|v| {
                v.as_u64()
                    .filter(|v| *v > 0 && *v <= u32::MAX as u64)
                    .ok_or_else(|| anyhow::anyhow!("Concurrency must be a positive integer"))
            })
            .transpose()?
            .unwrap_or_else(|| {
                crawl
                    .pointer("/__memory/maxSessionPermit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(80)
            }) as usize;
        let crawl_json = serde_json::to_string(&crawl)?;
        validate_options(&serde_json::from_str(&crawl_json)?)?;
        let (stop, mut stopping) = watch::channel(false);
        let (sender, results) = mpsc::channel(if crawl["httpOnly"] == true {
            concurrency.clamp(1, 8)
        } else {
            1
        });
        let task = tokio::spawn(async move {
            let mut remaining_depth = options.max_depth;
            if options.seed_options.is_some() {
                let seeds = tokio::select! {
                    _=stopping.changed()=>return Ok(()),
                    seeds=crate::discovery::deep_seeds(&root,&options)=>seeds,
                };
                frontier = bulkcrawl_core::deep::Frontier::new(&root, &seeds, options);
            }
            let scope = Arc::new(CrawlBrowser {
                reuse_contexts: true,
                ..Default::default()
            });
            let traversal: Result<()> = async {
                while !*stopping.borrow() {
                    let urls = frontier.urls();
                    if urls.is_empty() {
                        break;
                    }
                    scope.more_levels.store(remaining_depth > 0, Ordering::Relaxed);
                    let batch = launch(
                        urls,
                        serde_json::from_str(&crawl_json)?,
                        concurrency,
                        scope.clone(),
                    )?;
                    let outcome: Result<()> = async {
                        // This traversal is the only consumer of the level.
                        let mut results = batch.results.lock().await;
                        loop {
                            let value = tokio::select! {
                                _ = stopping.changed() => break,
                                value = results.recv() => value,
                            };
                            let Some(mut result) = value else {
                                break;
                            };
                            if let Some(hub) = callbacks.as_ref().filter(|hub|hub.has_hook("scoreUrls")) {
                                let mut wire = serde_json::json!({
                                    "url": result.url,
                                    "success": result.success,
                                    "data": result.data.as_ref().map(|data| serde_json::json!({
                                        "metadata": data.content.metadata,
                                        "links": data.content.links,
                                        "redirectedUrl": data.redirected_url,
                                    })),
                                });
                                let urls = frontier.score_candidates(&wire);
                                let mut scores = std::collections::HashMap::new();
                                if !urls.is_empty() {
                                    let timeout = serde_json::from_str::<CrawlOptions>(&crawl_json)?.timeout;
                                    let result = tokio::select! {
                                        _ = stopping.changed() => break,
                                        result = hub.fire("scoreUrls", None, serde_json::json!({"urls":urls}), timeout) => result,
                                    };
                                    ensure!(result.get("error").is_none(), "URL scorer failed: {}", result["error"]);
                                    let values: Vec<Vec<f64>> = serde_json::from_value(result["scores"].clone()).map_err(|_|anyhow::anyhow!("URL scorers must return finite numbers within the crawl timeout"))?;
                                    ensure!(values.len() == urls.len(), "URL scorer returned the wrong number of results");
                                    for (url, values) in urls.into_iter().zip(values) {scores.insert(url,frontier.normalize_score(&values));}
                                }
                                frontier.handle_scored(&mut wire, Some(&scores));
                                if let Some(data) = result.data.as_mut() {
                                    data.content.metadata = wire.pointer_mut("/data/metadata")
                                        .filter(|v| !v.is_null()).map(serde_json::Value::take);
                                }
                            } else {
                                frontier.handle_page(&mut result);
                            }
                            tokio::select! {
                                _ = stopping.changed() => break,
                                sent = sender.send(result) => if sent.is_err() { break; },
                            }
                            if frontier.done() {
                                break;
                            }
                        }
                        Ok(())
                    }
                    .await;
                    // Always close the active level, including errors and cancellation.
                    let closed = batch.close().await;
                    outcome?;
                    closed?;
                    if sender.is_closed() || *stopping.borrow() {
                        break;
                    }
                    frontier.advance();
                    remaining_depth = remaining_depth.saturating_sub(1);
                }
                Ok(())
            }
            .await;
            scope.release().await;
            traversal
        });
        Ok(Self {
            results: Mutex::new(results),
            stop,
            task: Mutex::new(Some(task)),
        })
    }

    /// Read the next completed page without serializing the result to JSON.
    pub async fn next_result(&self) -> Result<Option<CrawlResult>> {
        let result = self.results.lock().await.recv().await;
        if result.is_none() {
            self.join().await?;
        }
        Ok(result)
    }

    pub async fn next_json(&self) -> Result<Option<String>> {
        match self.results.lock().await.recv().await {
            Some(result) => Ok(Some(serde_json::to_string(&result)?)),
            None => {
                self.join().await?;
                Ok(None)
            }
        }
    }

    async fn join(&self) -> Result<()> {
        // A cancelled next_result() may be racing close(). Keep the handle
        // in its slot until the join completes so close() can still await it.
        let mut slot = self.task.lock().await;
        if let Some(task) = slot.as_mut() {
            let result = task.await;
            slot.take();
            result??;
        }
        Ok(())
    }

    pub fn cancel(&self) {
        self.stop.send_replace(true);
    }

    pub async fn close(&self) -> Result<()> {
        self.cancel();
        self.join().await
    }
}

impl Drop for CrawlBatch {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl CrawlBatch {
    pub fn start_smart(
        root: String,
        options: bulkcrawl_core::smart::Options,
        hub: Option<std::sync::Arc<super::hooks::HookSession>>,
    ) -> Result<Self> {
        let stream = options.stream;
        let mut state = bulkcrawl_core::smart::State::new(&root, options)?;
        let mut crawl = state.crawl_options();
        let concurrency = crawl
            .as_object_mut()
            .unwrap()
            .remove("concurrency")
            .and_then(|v| v.as_u64())
            .unwrap_or_else(|| {
                crawl
                    .pointer("/__memory/maxSessionPermit")
                    .and_then(|v| v.as_u64())
                    .unwrap_or(80)
            }) as usize;
        let crawl: crate::CrawlOptions = serde_json::from_value(crawl)?;
        validate_options(&crawl)?;
        let (stop, mut stopping) = watch::channel(false);
        let (sender, results) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            let mut seed = state.needs_seed(&root);
            let mut links = if seed {
                vec![bulkcrawl_core::smart::Link {
                    url: root,
                    depth: 0,
                    source_url: None,
                    ..Default::default()
                }]
            } else {
                let (updated, next) = crate::blocking::run(move || {
                    let next = state.next_batch();
                    (state, next)
                })
                .await?;
                state = updated;
                next
            };
            loop {
                if links.is_empty() {
                    break;
                }
                let batch = Self::start_hooked(
                    links.iter().map(|l| l.url.clone()).collect(),
                    crawl.clone(),
                    concurrency,
                    hub.clone(),
                )?;
                let collected:Result<Option<Vec<CrawlResult>>>=async {
                    let mut results=vec![];
                    loop {let next=tokio::select!{_=stopping.changed()=>return Ok(None),next=batch.next_result()=>next?};let Some(next)=next else{break;};results.push(next);}
                    Ok(Some(results))
                }.await;
                if !matches!(collected, Ok(Some(_))) {
                    batch.cancel();
                }
                let cleanup = batch.close().await;
                let Some(results) = collected? else {
                    return Ok(());
                };
                cleanup?;
                for mut result in results {
                    let fallback = bulkcrawl_core::smart::Link {
                        url: result.url.clone(),
                        depth: state.depth,
                        source_url: None,
                        ..Default::default()
                    };
                    let link = links
                        .iter()
                        .find(|l| l.url == result.url)
                        .unwrap_or(&fallback);
                    let mut wire = serde_json::to_value(&result)?;
                    let link = link.clone();
                    let (updated, result_wire) = crate::blocking::run(move || {
                        state.receive(&mut wire, &link);
                        (state, wire)
                    })
                    .await?;
                    state = updated;
                    let wire = result_wire;
                    if let Some(data) = result.data.as_mut() {
                        data.content.metadata = wire.pointer("/data/metadata").cloned();
                    }
                    if !seed || !stream {
                        tokio::select! {_=stopping.changed()=>return Ok(()),sent=sender.send(result)=>{if sent.is_err(){return Ok(());}}}
                    }
                    if !seed && state.page_limit() {
                        break;
                    }
                    if seed {
                        break;
                    }
                }
                if !seed {
                    state.end_batch();
                }
                seed = false;
                let (updated, next) = crate::blocking::run(move || {
                    let next = state.next_batch();
                    (state, next)
                })
                .await?;
                state = updated;
                links = next;
                if links.is_empty() || *stopping.borrow() {
                    break;
                }
            }
            Ok(())
        });
        Ok(Self {
            results: Mutex::new(results),
            stop,
            task: Mutex::new(Some(task)),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::time::timeout;

    #[tokio::test]
    async fn direct_http_workers_cancel_open_requests_and_release_admission() {
        use tokio::io::AsyncReadExt;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let client = super::super::client::State::default();
        let options: CrawlOptions = serde_json::from_value(json!({
            "networkPolicy":"local","httpOnly":true,"useHttp":true,
            "__clientId":client.id, "pacingMinMs":0, "pacingMaxMs":0
        }))
        .unwrap();
        let scheduler = super::super::client::scheduling(Some(client.id), 2);
        let batch = CrawlBatch::start(
            (0..10).map(|id| format!("{base}/{id}")).collect(),
            options,
            2,
        )
        .unwrap();
        timeout(Duration::from_secs(5), async {
            let mut sockets = Vec::new();
            for _ in 0..2 {
                let (mut socket, _) = listener.accept().await.unwrap();
                assert!(socket.read(&mut [0; 2048]).await.unwrap() > 0);
                sockets.push(socket);
            }
            assert_eq!(scheduler.permits.available_permits(), 0);
            batch.close().await.unwrap();
            for mut socket in sockets {
                let mut bytes = Vec::new();
                socket.read_to_end(&mut bytes).await.unwrap();
            }
            assert_eq!(scheduler.permits.available_permits(), 2);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn rotation_drains_active_readers_and_counts_each_visit_once() {
        let session = BrowserSlot::default();
        let pool = super::super::context_pool::Pool::default();
        session.visits.store(BROWSER_VISITS - 1, Ordering::Relaxed);
        drop(session.checkout(&pool, false).await);
        assert!(!session.exhausted());
        let last = session.checkout(&pool, true).await;
        assert!(session.exhausted());
        let queued = session.checkout(&pool, true);
        tokio::pin!(queued);
        assert!(futures::poll!(&mut queued).is_pending());
        drop(last);
        drop(queued.await);
        assert_eq!(session.visits.load(Ordering::Relaxed), 1);
        session.visits.store(BROWSER_VISITS, Ordering::Relaxed);
        let wave = (0..12).map(|_| async { drop(session.checkout(&pool, true).await) });
        timeout(Duration::from_secs(2), futures::future::join_all(wave))
            .await
            .unwrap();
        assert_eq!(session.visits.load(Ordering::Relaxed), 12);
    }

    #[tokio::test]
    #[ignore = "requires a working Chrome executable"]
    async fn exhausted_batch_replaces_the_browser() -> Result<()> {
        let options: CrawlOptions = serde_json::from_str(r#"{"timeout":10000}"#)?;
        let session = BrowserSlot::default();
        let contexts = super::super::context_pool::Pool::default();
        let pool = Arc::<super::super::pool::Pool>::default();
        session.visits.store(BROWSER_VISITS - 1, Ordering::Relaxed);
        let old = session.checkout(&contexts, true).await;
        let lease = old
            .get_or_try_init(|| async {
                Lease::acquire(&options, &pool, false).await.map(Arc::new)
            })
            .await?;
        let browser = &lease.session.browser;
        let address = browser.websocket_address().clone();
        drop(old);
        let fresh = session.checkout(&contexts, true).await;
        assert!(fresh.get().is_none());
        let next = fresh
            .get_or_try_init(|| async {
                Lease::acquire(&options, &pool, false).await.map(Arc::new)
            })
            .await?;
        assert_ne!(&address, next.session.browser.websocket_address());
        drop(fresh);
        session.release(contexts).await;
        Ok(())
    }

    fn fake_batch(
        urls: Vec<String>,
        closed: Arc<AtomicUsize>,
        hold_open: bool,
    ) -> Result<CrawlBatch> {
        let (stop, mut stopping) = watch::channel(false);
        let (sender, results) = mpsc::channel(1);
        let task = tokio::spawn(async move {
            struct Closed(Arc<AtomicUsize>);
            impl Drop for Closed {
                fn drop(&mut self) {
                    self.0.fetch_add(1, Ordering::SeqCst);
                }
            }
            let _closed = Closed(closed);
            for url in urls {
                let links = if url == "https://example.com/" {
                    vec!["https://example.com/a", "https://example.com/b"]
                } else {
                    vec![]
                };
                let result = CrawlResult::from_response(
                    &url,
                    Ok(crate::CrawlData {
                        content: bulkcrawl_core::content::ContentData {
                            metadata: Some(json!({})),
                            links: Some(
                                links
                                    .into_iter()
                                    .map(|href| bulkcrawl_core::content::Link {
                                        rel: vec![],
                                        href: href.into(),
                                        text: None,
                                        title: None,
                                        domain: "example.com".into(),
                                    })
                                    .collect(),
                            ),
                            ..Default::default()
                        },
                        raw_html: None,
                        access_block: None,
                        response_headers: None,
                        redirected_url: url.clone(),
                        status: 200,
                        response_time_ms: 0,
                        fetch_mode: "browser",
                    }),
                );
                tokio::select! {
                    _ = stopping.changed() => return Ok(()),
                    sent = sender.send(result) => if sent.is_err() { return Ok(()); },
                }
            }
            if hold_open {
                let _ = stopping.changed().await;
            }
            Ok(())
        });
        Ok(CrawlBatch {
            results: Mutex::new(results),
            stop,
            task: Mutex::new(Some(task)),
        })
    }

    #[tokio::test]
    async fn deep_levels_share_one_lazy_browser_scope_and_release_it_on_error_or_completion() {
        for fail_second_level in [false, true] {
            let seen = Arc::new(std::sync::Mutex::new(
                Vec::<std::sync::Weak<CrawlBrowser>>::new(),
            ));
            let observed = seen.clone();
            let batch = CrawlBatch::start_deep_with(
                "https://example.com/".into(),
                serde_json::from_value(json!({"maxDepth":1})).unwrap(),
                move |urls, _, _, scope| {
                    let mut levels = observed.lock().unwrap();
                    assert_eq!(scope.more_levels.load(Ordering::Relaxed), levels.is_empty());
                    assert!(
                        scope.session.session.try_read().unwrap().get().is_none(),
                        "no browser needed for synthetic results"
                    );
                    if let Some(first) = levels.first() {
                        assert!(Arc::ptr_eq(&first.upgrade().unwrap(), &scope));
                        assert!(
                            scope.created.get().is_some(),
                            "creation hook must not reset"
                        );
                    } else {
                        scope.created.set(()).unwrap();
                    }
                    levels.push(Arc::downgrade(&scope));
                    if fail_second_level && levels.len() == 2 {
                        anyhow::bail!("fixture level failed");
                    }
                    fake_batch(urls, Arc::default(), false)
                },
            )
            .unwrap();
            let result = timeout(Duration::from_secs(2), async {
                while batch.next_result().await?.is_some() {}
                Ok::<_, anyhow::Error>(())
            })
            .await
            .unwrap();
            if fail_second_level {
                assert_eq!(result.unwrap_err().to_string(), "fixture level failed");
            } else {
                result.unwrap();
            }
            let levels = seen.lock().unwrap();
            assert_eq!(levels.len(), 2);
            assert!(levels.iter().all(|scope| scope.upgrade().is_none()));
        }
    }

    #[tokio::test]
    async fn cancelled_receive_does_not_detach_cleanup() {
        let (stop, mut stopping) = watch::channel(false);
        let (sender, results) = mpsc::channel(1);
        drop(sender);
        let (finished, mut cleaned) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            stopping.changed().await.unwrap();
            tokio::task::yield_now().await;
            finished.send(()).unwrap();
            Ok(())
        });
        let batch = CrawlBatch {
            results: Mutex::new(results),
            stop,
            task: Mutex::new(Some(task)),
        };
        // Poll once past the closed results channel into the still-pending join.
        assert!(futures::poll!(Box::pin(batch.next_result())).is_pending());
        batch.close().await.unwrap();
        assert_eq!(cleaned.try_recv(), Ok(()));
    }

    #[tokio::test]
    async fn deep_runner_enforces_success_limit_and_attaches_parent_metadata() {
        let closed = Arc::new(AtomicUsize::new(0));
        let track = closed.clone();
        let batch = CrawlBatch::start_deep_with(
            "https://example.com/".into(),
            serde_json::from_value(json!({"maxDepth":3,"maxPages":2})).unwrap(),
            move |urls, options, concurrency, _scope| {
                assert!(options.formats.contains(&crate::Format::Links));
                assert!(options.formats.contains(&crate::Format::Markdown));
                assert_eq!(concurrency, 80);
                fake_batch(urls, track.clone(), false)
            },
        )
        .unwrap();
        timeout(Duration::from_secs(2), async {
            let root: serde_json::Value =
                serde_json::from_str(&batch.next_json().await.unwrap().unwrap()).unwrap();
            let child: serde_json::Value =
                serde_json::from_str(&batch.next_json().await.unwrap().unwrap()).unwrap();
            assert_eq!(
                root["data"]["metadata"],
                json!({"depth":0,"parentUrl":null})
            );
            assert_eq!(
                child["data"]["metadata"],
                json!({"depth":1,"parentUrl":"https://example.com/"})
            );
            assert!(batch.next_json().await.unwrap().is_none());
            batch.close().await.unwrap();
        })
        .await
        .unwrap();
        assert_eq!(closed.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn deep_close_cancels_and_joins_the_active_level() {
        let closed = Arc::new(AtomicUsize::new(0));
        let launches = Arc::new(AtomicUsize::new(0));
        let (track, starts) = (closed.clone(), launches.clone());
        let scope_ref = Arc::new(std::sync::Mutex::new(std::sync::Weak::new()));
        let observed = scope_ref.clone();
        let batch = CrawlBatch::start_deep_with(
            "https://example.com/".into(),
            serde_json::from_value(json!({"maxDepth":3})).unwrap(),
            move |urls, _, _, scope| {
                *observed.lock().unwrap() = Arc::downgrade(&scope);
                starts.fetch_add(1, Ordering::SeqCst);
                fake_batch(urls, track.clone(), true)
            },
        )
        .unwrap();
        timeout(Duration::from_secs(2), async {
            assert!(batch.next_json().await.unwrap().is_some());
            batch.close().await.unwrap();
            assert!(batch.next_json().await.unwrap().is_none());
        })
        .await
        .unwrap();
        assert_eq!(closed.load(Ordering::SeqCst), 1);
        assert_eq!(launches.load(Ordering::SeqCst), 1);
        assert!(scope_ref.lock().unwrap().upgrade().is_none());
    }
}

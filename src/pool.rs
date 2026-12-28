//! One idle session per client. Compatible overlapping reads can also
//! lease the active browser, each with a separate, disposable context.
use crate::{BrowserSession, CrawlOptions};
use bulkcrawl_core::network::Policy;
use chromiumoxide::{
    Page,
    cdp::browser_protocol::{
        browser::BrowserContextId,
        target::{CreateBrowserContextParams, CreateTargetParams},
    },
};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::net::TcpSocket;

use std::{
    ffi::OsString,
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::oneshot;

pub(super) fn can_share_read(options: &CrawlOptions) -> bool {
    options.client_id.is_some()
        && options.managed_browser.is_none()
        && options.proxy.is_none()
        && options.request_rules.is_none()
        && options.stealth != Some(true)
        && !options.capture_network_requests
        && !options.capture_console_messages
        && !options.use_interactions
        && !options.use_http
}

// Never park a tab that has navigated or been exposed to a hook. The
// reserved port cannot accept connections until checkout under the next
// request's guard. No URL, credentials, DNS answer or dial is retained.
pub(crate) struct Blank {
    pub id: BrowserContextId,
    pub page: Page,
    pub socket: Option<TcpSocket>,
}

pub(crate) struct Slot<T>(Mutex<Option<oneshot::Sender<oneshot::Sender<T>>>>);
impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self(Mutex::new(None))
    }
}
impl<T: Send + 'static> Slot<T> {
    async fn take(&self) -> Option<T> {
        let request = self.0.lock().unwrap().take()?;
        let (send, receive) = oneshot::channel();
        request.send(send).ok()?;
        receive.await.ok()
    }
    fn put<F, G>(
        &self,
        mut value: T,
        ttl: Duration,
        trim_after: Duration,
        trim: impl FnOnce(T) -> G + Send + 'static,
        close: impl FnOnce(T) -> F + Send + 'static,
    ) where
        F: Future<Output = ()> + Send + 'static,
        G: Future<Output = Option<T>> + Send + 'static,
    {
        let (send, mut receive) = oneshot::channel();
        *self.0.lock().unwrap() = Some(send);
        let deadline = tokio::time::Instant::now() + ttl;
        tokio::spawn(async move {
            // Keep exclusive ownership in this task through disposal. A
            // checkout arriving while trimming receives the same browser
            // only after the blank context has been closed successfully.
            let early = tokio::time::timeout(trim_after.min(ttl), &mut receive).await;
            let recipient = match early {
                Ok(result) => result.ok(),
                Err(_) if trim_after < ttl => {
                    let Some(trimmed) = trim(value).await else {
                        return;
                    };
                    value = trimmed;
                    tokio::time::timeout_at(deadline, receive)
                        .await
                        .ok()
                        .and_then(Result::ok)
                }
                Err(_) => None,
            };
            let unused = match recipient {
                Some(reply) => reply.send(value).err(),
                None => Some(value),
            };
            if let Some(value) = unused {
                close(value).await;
            }
        });
    }
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Key {
    timeout: u64,
    executable: Option<OsString>,
    profile: Option<OsString>,
    stealth: bool,
    policy: Option<Policy>,
    short_read: bool,
}
impl Key {
    fn new(options: &CrawlOptions) -> Self {
        Self {
            timeout: options.timeout,
            executable: std::env::var_os("BULKCRAWL_CHROME_EXECUTABLE"),
            profile: std::env::var_os("BULKCRAWL_BENCHMARK_PROFILE"),
            stealth: options.stealth == Some(true),
            policy: options.network_policy,
            short_read: false,
        }
    }
}

#[derive(Default)]
pub(crate) struct Pool {
    idle: Slot<(Key, BrowserSession, Option<Blank>)>,
    // The client must never keep a busy lease alive. Serializing the
    // first launch also prevents simultaneous cold calls starting N browsers.
    active: tokio::sync::Mutex<Option<(Key, Weak<Lease>)>>,
}

impl Pool {
    pub async fn close_idle(&self) {
        if let Some((_, mut session, _)) = self.idle.take().await {
            session.shutdown().await;
        }
    }
}
pub(super) struct Lease {
    pub session: BrowserSession,
    blank: Mutex<Option<Blank>>,
    prepare_after: Option<Duration>,
    reuse: Option<(Arc<Pool>, Key)>,
    visits: AtomicUsize,
    overlap: tokio::sync::Notify,
    // Increment before sending CreateBrowserContext. A dropped future or failed
    // disposal leaves this positive and forces retirement of the entire session.
    pub contexts: AtomicUsize,
}
impl Lease {
    // The first checkout can take the blank tab. Its context is never
    // returned to the pool. Once calls overlap, stop preparing new tabs.
    pub async fn shared(options: &CrawlOptions, pool: &Arc<Pool>) -> anyhow::Result<Arc<Self>> {
        debug_assert!(can_share_read(options));
        let mut key = Key::new(options);
        key.short_read =
            crate::context_pool::plain_read(options) && crate::readiness::automatic(options);
        let mut active = pool.active.lock().await;
        if let Some((prior, weak)) = &*active
            && *prior == key
            && let Some(lease) = weak.upgrade()
        {
            if !lease.session.events.is_finished()
                && lease.visits.load(Ordering::Relaxed) < crate::batch::BROWSER_VISITS
            {
                lease.visits.fetch_add(1, Ordering::Relaxed);
                lease.overlap.notify_one();
                return Ok(lease);
            }
            // The final active reader may have finished while we
            // inspected the lease. Never shut down a sibling's browser.
            if let Some(mut retired) = Arc::into_inner(lease) {
                retired.session.shutdown().await;
            }
        }
        // Sharing a browser does not require opening an extra renderer.
        // Leave speculative work off unless a latency-sensitive host opts in.
        let prepare =
            std::env::var_os("BULKCRAWL_PREPARE_TAB").as_deref() == Some(std::ffi::OsStr::new("1"));
        let lease = Arc::new(Self::acquire_key(options, pool, prepare, key.clone()).await?);
        *active = Some((key, Arc::downgrade(&lease)));
        Ok(lease)
    }

    pub fn may_prepare_tab(&self) -> bool {
        self.prepare_after.is_some() && self.single_visit()
    }

    fn single_visit(&self) -> bool {
        self.visits.load(Ordering::Relaxed) == 1
    }

    pub fn take_blank(&self) -> Option<Blank> {
        self.blank.lock().unwrap().take()
    }

    async fn prepare_blank(&self, policy: Option<Policy>) -> anyhow::Result<()> {
        let mut params = CreateBrowserContextParams {
            dispose_on_detach: Some(true),
            ..Default::default()
        };
        let socket = if policy.is_some() {
            let socket = TcpSocket::new_v4()?;
            socket.bind(([127, 0, 0, 1], 0).into())?;
            params.proxy_server = Some(format!("http://{}", socket.local_addr()?));
            params.proxy_bypass_list = Some("<-loopback>".into());
            Some(socket)
        } else {
            None
        };
        let browser = &self.session.browser;
        self.contexts.fetch_add(1, Ordering::Relaxed);
        let id = browser.create_browser_context(params).await?;
        let target = CreateTargetParams::builder()
            .url("about:blank")
            .background(true)
            .browser_context_id(id.clone())
            .build()
            .map_err(|e| anyhow::anyhow!(e))?;
        let page = browser.new_read_page(target).await?;
        *self.blank.lock().unwrap() = Some(Blank { id, page, socket });
        self.contexts.fetch_sub(1, Ordering::Relaxed);
        Ok(())
    }

    // Check only while a spare exists and a slow page is still loading.
    // Include DOM and backing storage, not just live JavaScript objects.
    async fn spare_pressure(&self, active: &std::sync::OnceLock<Page>, gate: &crate::memory::Gate) {
        use chromiumoxide::cdp::js_protocol::runtime::GetHeapUsageParams;
        const HEAP_BUDGET: f64 = 32.0 * 1024.0 * 1024.0;
        loop {
            tokio::time::sleep(Duration::from_millis(350)).await;
            if gate.pressure() {
                return;
            }
            if let Some(page) = active.get()
                && let Ok(snapshot) = page.execute(GetHeapUsageParams::default()).await
            {
                let heap = snapshot.result;
                if heap.used_size + heap.embedder_heap_used_size + heap.backing_storage_size
                    >= HEAP_BUDGET
                {
                    return;
                }
            }
        }
    }

    async fn discard_blank(&self) {
        let Some(blank) = self.take_blank() else {
            return;
        };
        self.contexts.fetch_add(1, Ordering::Relaxed);
        if matches!(
            tokio::time::timeout(
                Duration::from_millis(200),
                self.session.browser.dispose_browser_context(blank.id)
            )
            .await,
            Ok(Ok(()))
        ) {
            self.contexts.fetch_sub(1, Ordering::Relaxed);
        }
    }

    // Speculation is limited to already reused sessions. Give short visits
    // a chance to finish and keep the real page deadline independent.
    // Interrupted context creation leaves the counter positive, so the
    // browser retires instead of handing out a partially set up target.
    pub async fn prepare_during<T>(
        &self,
        read: impl Future<Output = T>,
        active: &std::sync::OnceLock<Page>,
        gate: &crate::memory::Gate,
    ) -> T {
        let Some(delay) = self.prepare_after else {
            return read.await;
        };
        let policy = self.reuse.as_ref().and_then(|(_, key)| key.policy);
        tokio::pin!(read);
        tokio::select! {
            biased;
            data = &mut read => return data,
            _ = tokio::time::sleep(delay) => {}
        }
        if !self.single_visit() || gate.pressure() {
            return read.await;
        }
        let done = tokio::sync::Notify::new();
        let (data, _) = tokio::join!(
            async {
                let data = read.await;
                done.notify_one();
                data
            },
            async {
                if matches!(
                    tokio::time::timeout(Duration::from_millis(200), self.prepare_blank(policy))
                        .await,
                    Ok(Ok(()))
                ) {
                    tokio::select! {
                        biased;
                        _ = self.overlap.notified() => self.discard_blank().await,
                        _ = done.notified() => {}
                        _ = self.spare_pressure(active, gate) => self.discard_blank().await,
                    }
                }
            }
        );
        data
    }

    pub async fn acquire(
        options: &CrawlOptions,
        pool: &Arc<Pool>,
        warm: bool,
    ) -> anyhow::Result<Self> {
        Self::acquire_key(options, pool, warm, Key::new(options)).await
    }

    async fn acquire_key(
        options: &CrawlOptions,
        pool: &Arc<Pool>,
        warm: bool,
        key: Key,
    ) -> anyhow::Result<Self> {
        let budget = Duration::from_millis(options.timeout);
        let short_read = key.short_read;
        let mut available = None;
        let mut blank = None;
        let reuse = if options.client_id.is_some() && options.managed_browser.is_none() {
            if let Some((prior, mut session, spare)) = pool.idle.take().await {
                // Use the work needed for checkout as the liveness probe.
                // A stale target must fail here, before consuming a request's
                // dial or starting its navigation. No user operation is retried.
                let checkout = || async {
                    match spare.as_ref() {
                        Some(tab) if warm => tab.page.bring_to_front().await.is_ok(),
                        Some(tab) => session
                            .browser
                            .dispose_browser_context(tab.id.clone())
                            .await
                            .is_ok(),
                        None => session.browser.version().await.is_ok(),
                    }
                };
                if prior == key
                    && !session.events.is_finished()
                    && tokio::time::timeout(budget.min(Duration::from_secs(1)), checkout())
                        .await
                        .unwrap_or(false)
                {
                    if warm {
                        blank = spare;
                    }
                    available = Some(session);
                } else {
                    session.shutdown().await;
                }
            }
            Some((pool.clone(), key))
        } else {
            None
        };
        // The first reused call must prove long enough to justify setup.
        // On a prepared checkout navigation starts almost immediately. Move
        // the next setup into the initial network wait, ahead of hydration.
        let prepare_after = (warm && available.is_some())
            .then(|| Duration::from_millis(if blank.is_some() { 12 } else { 55 }));
        let session = match available {
            Some(session) => session,
            None if short_read => {
                BrowserSession::launch_with_profile(budget, options, true).await?
            }
            None => BrowserSession::launch(budget, options).await?,
        };
        Ok(Self {
            session,
            blank: Mutex::new(blank),
            prepare_after,
            reuse,
            visits: AtomicUsize::new(1),
            overlap: Default::default(),
            contexts: Default::default(),
        })
    }
    pub async fn release(mut self) {
        if let Some((pool, key)) = self.reuse
            && self.contexts.into_inner() == 0
            && !self.session.events.is_finished()
            && self.visits.into_inner() < crate::batch::BROWSER_VISITS
        {
            pool.idle.put(
                (key, self.session, self.blank.into_inner().unwrap()),
                Duration::from_secs(30),
                Duration::from_secs(2),
                |(key, mut session, blank)| async move {
                    if let Some(blank) = blank
                        && !matches!(
                            tokio::time::timeout(
                                Duration::from_millis(500),
                                session.browser.dispose_browser_context(blank.id)
                            )
                            .await,
                            Ok(Ok(()))
                        )
                    {
                        session.shutdown().await;
                        return None;
                    }
                    Some((key, session, None))
                },
                |(_, mut session, _)| async move { session.shutdown().await },
            );
            return;
        }
        self.session.shutdown().await;
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn telemetry_needs_a_full_network_buffer() {
        let mut options: CrawlOptions =
            serde_json::from_str(r#"{"__clientId":1,"useHttp":false}"#).unwrap();
        assert!(can_share_read(&options));
        options.capture_network_requests = true;
        assert!(!can_share_read(&options));
        options.capture_network_requests = false;
        options.capture_console_messages = true;
        assert!(!can_share_read(&options));
    }

    #[tokio::test]
    async fn idle_trim_precedes_checkout_and_is_exclusive() {
        let pool = Slot::default();
        let (started, wait) = oneshot::channel();
        let (release, done) = oneshot::channel();
        pool.put(
            2u8,
            Duration::from_secs(10),
            Duration::from_millis(5),
            move |n| async move {
                started.send(()).unwrap();
                done.await.unwrap();
                Some(n - 1)
            },
            |_| async { panic!("unexpected close") },
        );
        wait.await.unwrap();
        let (result, _) = tokio::join!(pool.take(), async { release.send(()).unwrap() });
        assert_eq!(result, Some(1));
        assert!(pool.take().await.is_none());
    }
    #[tokio::test]
    async fn exclusive_checkout_replacement_expiry_and_drop() {
        let a = Slot::default();
        let b = Slot::default();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let park = |pool: &Slot<u8>, n, ttl| {
            let tx = tx.clone();
            pool.put(
                n,
                ttl,
                ttl,
                |v| async move { Some(v) },
                move |v| async move { tx.send(v).unwrap() },
            );
        };
        let long = Duration::from_secs(60);
        park(&a, 1, long);
        assert_eq!(b.take().await, None);
        assert_eq!(tokio::join!(a.take(), a.take()), (Some(1), None));
        park(&a, 2, long);
        park(&a, 3, long);
        assert_eq!(rx.recv().await, Some(2));
        drop(a);
        assert_eq!(rx.recv().await, Some(3));
        park(&b, 4, Duration::from_millis(5));
        assert_eq!(rx.recv().await, Some(4));
        assert_eq!(b.take().await, None);
    }
}

#[tokio::test]
#[ignore = "requires a working Chrome executable"]
async fn chrome_reuse_and_retirement() {
    let pool = Arc::<Pool>::default();
    let options: CrawlOptions =
        serde_json::from_str(r#"{"__clientId":1,"timeout":10000}"#).unwrap();
    let first = Lease::acquire(&options, &pool, false).await.unwrap();
    let address = first.session.browser.websocket_address().clone();
    first.release().await;
    let second = Lease::acquire(&options, &pool, false).await.unwrap();
    assert_eq!(&address, second.session.browser.websocket_address());
    second
        .contexts
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    second.release().await;
    assert!(pool.idle.take().await.is_none());
    let third = Lease::acquire(&options, &pool, false).await.unwrap();
    assert_ne!(&address, third.session.browser.websocket_address());
    third.release().await;
    pool.close_idle().await;
    assert!(pool.idle.take().await.is_none());
}

#[tokio::test]
#[ignore = "requires a working Chrome executable"]
async fn overlapping_reads_share_only_a_compatible_browser() -> anyhow::Result<()> {
    let pool = Arc::<Pool>::default();
    let mut options: CrawlOptions = serde_json::from_str(
        r#"{"__clientId":1,"useHttp":false,"stealth":false,"timeout":10000}"#,
    )?;
    let (a, b) = tokio::try_join!(
        Lease::shared(&options, &pool),
        Lease::shared(&options, &pool)
    )?;
    assert!(Arc::ptr_eq(&a, &b));
    assert!(!a.single_visit());
    let address = a.session.browser.websocket_address().clone();
    assert!(Arc::into_inner(a).is_none());
    assert!(pool.idle.take().await.is_none());
    // A client changing policy may not acquire the active local browser.
    options.network_policy = Some(Policy::Public);
    let other = Lease::shared(&options, &pool).await?;
    assert_ne!(other.session.browser.websocket_address(), &address);
    b.session.browser.version().await?;
    Arc::into_inner(other).unwrap().release().await;
    pool.close_idle().await;
    Arc::into_inner(b).unwrap().release().await;
    options.network_policy = None;
    let next = Lease::shared(&options, &pool).await?;
    assert_eq!(next.session.browser.websocket_address(), &address);
    assert!(next.single_visit());
    assert_eq!(
        next.may_prepare_tab(),
        std::env::var_os("BULKCRAWL_PREPARE_TAB").as_deref() == Some(std::ffi::OsStr::new("1"))
    );
    // A continuously busy client cannot keep allocating contexts forever
    // on one browser. Current work must still finish after replacement.
    next.visits
        .store(crate::batch::BROWSER_VISITS, Ordering::Relaxed);
    let replacement = Lease::shared(&options, &pool).await?;
    assert_ne!(replacement.session.browser.websocket_address(), &address);
    next.session.browser.version().await?;
    Arc::into_inner(next).unwrap().release().await;
    assert!(pool.idle.take().await.is_none());
    Arc::into_inner(replacement).unwrap().release().await;
    pool.close_idle().await;
    Ok(())
}

#[tokio::test]
#[ignore = "requires a working Chrome executable"]
async fn single_use_blank_and_incompatible_checkout() {
    let pool = Arc::<Pool>::default();
    let options: CrawlOptions =
        serde_json::from_str(r#"{"__clientId":1,"timeout":10000,"networkPolicy":"public"}"#)
            .unwrap();
    let first = Lease::acquire(&options, &pool, true).await.unwrap();
    assert!(first.prepare_after.is_none());
    first.release().await;
    let second = Lease::acquire(&options, &pool, true).await.unwrap();
    assert_eq!(second.prepare_after, Some(Duration::from_millis(55)));
    second.prepare_blank(options.network_policy).await.unwrap();
    second.release().await;
    let third = Lease::acquire(&options, &pool, true).await.unwrap();
    assert_eq!(third.prepare_after, Some(Duration::from_millis(12)));
    let blank = third.take_blank().unwrap();
    assert!(third.take_blank().is_none());
    assert_eq!(
        blank.page.url().await.unwrap().as_deref(),
        Some("about:blank")
    );
    let addr = blank.socket.as_ref().unwrap().local_addr().unwrap();
    assert!(tokio::net::TcpStream::connect(addr).await.is_err());
    third
        .session
        .browser
        .dispose_browser_context(blank.id)
        .await
        .unwrap();
    third.prepare_blank(options.network_policy).await.unwrap();
    let address = third.session.browser.websocket_address().clone();
    third.release().await;

    // An incompatible call (e.g. hooks) must see no spare target.
    let hooked = Lease::acquire(&options, &pool, false).await.unwrap();
    assert_eq!(hooked.session.browser.websocket_address(), &address);
    assert!(hooked.take_blank().is_none());
    assert!(hooked.session.browser.pages().await.unwrap().is_empty());
    hooked.release().await;
    pool.close_idle().await;
}

#[tokio::test]
#[ignore = "requires a working Chrome executable"]
async fn closed_blank_retires_before_navigation() {
    let pool = Arc::<Pool>::default();
    let options: CrawlOptions =
        serde_json::from_str(r#"{"__clientId":1,"timeout":10000}"#).unwrap();
    let first = Lease::acquire(&options, &pool, true).await.unwrap();
    let address = first.session.browser.websocket_address().clone();
    first.prepare_blank(None).await.unwrap();
    let id = first.blank.lock().unwrap().as_ref().unwrap().id.clone();
    first
        .session
        .browser
        .dispose_browser_context(id)
        .await
        .unwrap();
    first.release().await;
    let next = Lease::acquire(&options, &pool, true).await.unwrap();
    assert_ne!(&address, next.session.browser.websocket_address());
    assert!(next.take_blank().is_none());
    next.release().await;
    pool.close_idle().await;
}

#[tokio::test]
#[ignore = "requires a working Chrome executable"]
async fn release_spare_on_large_page_or_idle_only() -> anyhow::Result<()> {
    let pool = Arc::<Pool>::default();
    let options: CrawlOptions = serde_json::from_str(r#"{"__clientId":1,"timeout":10000}"#)?;
    let first = Lease::acquire(&options, &pool, true).await?;
    let address = first.session.browser.websocket_address().clone();
    first.release().await;
    let second = Lease::acquire(&options, &pool, true).await?;
    assert_eq!(second.session.browser.websocket_address(), &address);
    let active = std::sync::OnceLock::new();
    let page = second.session.browser.new_page("about:blank").await?;
    crate::actions::evaluate(
        &page,
        "window.payload = new Uint8Array(48*1024*1024); window.payload.length".into(),
    )
    .await?;
    assert!(active.set(page.clone()).is_ok());
    let gate = crate::memory::Gate::new(Default::default())?;
    second
        .prepare_during(
            tokio::time::sleep(Duration::from_millis(1300)),
            &active,
            &gate,
        )
        .await;
    assert!(second.take_blank().is_none());
    assert_eq!(
        crate::actions::evaluate(&page, "window.payload.length".into()).await?,
        48 * 1024 * 1024
    );
    page.close().await?;
    // Slow Chrome hosts can exceed the speculative tab's 200 ms setup or
    // disposal deadline. In that case the session must be retired. Test
    // idle trimming independently, starting with a known clean lease.
    let interrupted = second.contexts.load(Ordering::Relaxed) != 0;
    second.release().await;
    let clean = Lease::acquire(&options, &pool, true).await?;
    if interrupted {
        assert_ne!(clean.session.browser.websocket_address(), &address);
    } else {
        assert_eq!(clean.session.browser.websocket_address(), &address);
    }
    let address = clean.session.browser.websocket_address().clone();
    clean.prepare_blank(None).await?;
    clean.release().await;
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let third = Lease::acquire(&options, &pool, true).await?;
    assert_eq!(third.session.browser.websocket_address(), &address);
    assert!(third.take_blank().is_none());
    assert!(third.session.browser.pages().await?.is_empty());
    third.release().await;
    pool.close_idle().await;
    Ok(())
}

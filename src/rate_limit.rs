//! Configurable per-domain pacing with Crawl4AI-compatible dispatcher defaults.
use std::sync::atomic::{AtomicBool, Ordering};
use std::{collections::HashMap, sync::Mutex, time::Duration};
use tokio::time::Instant;
#[derive(Default)]
struct State {
    delay: f64,
    last: Option<Instant>,
    failures: u32,
    pending: Option<Window>,
    blocked_until: Option<Instant>,
}

// Siblings already queued for one domain can wait concurrently, even when
// all workers are busy. Keep just a deadline and count, not a task per URL.
struct Window {
    ready: Instant,
    remaining: usize,
}
pub struct Limiter {
    tracking: AtomicBool,
    domains: Mutex<HashMap<String, State>>,
    base_delay: [f64; 2],
}
impl Default for Limiter {
    fn default() -> Self {
        Self::new(100, 400)
    }
}
fn domain(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_owned))
        .unwrap_or_else(|| url.to_owned())
}
fn update(delay: f64, failures: u32, status: i64, random: f64, base: [f64; 2]) -> (f64, u32, bool) {
    if [429, 503].contains(&status) {
        let failures = failures + 1;
        if failures > 3 {
            (delay, failures, false)
        } else {
            let delay = if delay == 0.0 { 0.1 } else { delay };
            (
                // Disabling normal pacing must not disable failure backoff.
                (delay * 2.0 * (0.75 + random * 0.5)).min(60.0),
                failures,
                true,
            )
        }
    } else {
        (
            (base[0] + random * (base[1] - base[0])).max(delay * 0.75),
            0,
            true,
        )
    }
}
impl Limiter {
    pub fn new(min_ms: u64, max_ms: u64) -> Self {
        debug_assert!(min_ms <= max_ms && max_ms <= 60_000);
        Self {
            tracking: AtomicBool::new(max_ms != 0),
            domains: Mutex::new(HashMap::new()),
            base_delay: [min_ms as f64 / 1000.0, max_ms as f64 / 1000.0],
        }
    }
    // A traversal runs one level at a time. Never carry unused admissions
    // over to newly discovered links. Keep the last start and any backoff.
    pub fn begin_level(&self) {
        for state in self.domains.lock().unwrap().values_mut() {
            state.pending = None;
        }
    }

    pub async fn wait(&self, url: &str, concurrency: usize) {
        if !self.tracking.load(Ordering::Acquire) {
            return;
        }
        let key = domain(url);
        let mut ready = {
            let mut domains = self.domains.lock().unwrap();
            let state = domains.entry(key.clone()).or_default();
            let now = Instant::now();
            let Some(last) = state.last else {
                state.delay = self.base_delay[0]
                    + rand::random::<f64>() * (self.base_delay[1] - self.base_delay[0]);
                state.last = Some(now);
                return;
            };
            let next = last + Duration::from_secs_f64(state.delay);
            if concurrency <= 1
                || state.failures > 0
                || state.delay > self.base_delay[1]
                || state.blocked_until.is_some_and(|until| until > now)
            {
                // Serial callers, retries and recovering domains wait afresh.
                state.pending = None;
                next
            } else {
                // Bound lookahead to eight worker groups and at most 32 URLs.
                let window = state.pending.get_or_insert_with(|| Window {
                    ready: next,
                    remaining: concurrency.saturating_mul(8).min(32),
                });
                let ready = window.ready;
                window.remaining -= 1;
                if window.remaining == 0 {
                    state.pending = None;
                }
                ready
            }
        };
        loop {
            if ready > Instant::now() {
                tokio::time::sleep_until(ready).await;
            }
            // A sibling may have received a 429/503 while we were asleep.
            let mut domains = self.domains.lock().unwrap();
            let state = domains.get_mut(&key).unwrap();
            let now = Instant::now();
            if let Some(until) = state.blocked_until.filter(|until| *until > now) {
                ready = until;
                continue;
            }
            state.last = Some(now);
            return;
        }
    }
    pub fn finish(&self, url: &str, status: i64) -> bool {
        // With pacing disabled, track domains lazily from the first
        // throttling response. Requests in flight must still see backoff.
        let throttled = matches!(status, 429 | 503);
        if !throttled && !self.tracking.load(Ordering::Acquire) {
            return true;
        }
        let key = domain(url);
        let mut domains = self.domains.lock().unwrap();
        let state = if throttled {
            let state = domains.entry(key).or_default();
            state.last.get_or_insert_with(Instant::now);
            self.tracking.store(true, Ordering::Release);
            state
        } else if let Some(state) = domains.get_mut(&key) {
            state
        } else {
            return true;
        };
        let (delay, failures, allowed) = update(
            state.delay,
            state.failures,
            status,
            rand::random(),
            self.base_delay,
        );
        state.delay = delay;
        state.failures = failures;
        if failures > 0 {
            state.pending = None;
            let until = Instant::now() + Duration::from_secs_f64(delay);
            state.blocked_until = Some(state.blocked_until.map_or(until, |old| old.max(until)));
        }
        allowed
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_legacy_range_preserves_reference_backoff_contract() {
        let rows: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../tests/rate-limit-contract.json")).unwrap();
        for row in rows {
            let (delay, failures, allowed) = update(
                row["delay"].as_f64().unwrap(),
                row["failures"].as_u64().unwrap() as u32,
                row["status"].as_i64().unwrap(),
                row["random"].as_f64().unwrap(),
                [1.0, 3.0],
            );
            assert_eq!(delay, row["expected"]["delay"].as_f64().unwrap());
            assert_eq!(
                failures as u64,
                row["expected"]["failures"].as_u64().unwrap()
            );
            assert_eq!(allowed, row["expected"]["allowed"].as_bool().unwrap());
        }
    }
    #[test]
    fn backoff_and_recovery_follow_reference_boundaries() {
        let mut delay = 2.0;
        let mut fails = 0;
        for expected in [4.0, 8.0, 16.0] {
            let value = update(delay, fails, 429, 0.5, [0.1, 0.4]);
            assert_eq!(value, (expected, fails + 1, true));
            delay = value.0;
            fails = value.1;
        }
        assert_eq!(update(delay, fails, 503, 0.5, [0.1, 0.4]), (16.0, 4, false));
        assert_eq!(update(16.0, 4, 200, 0.0, [0.1, 0.4]), (12.0, 0, true));
        assert_eq!(update(60.0, 0, 429, 1.0, [0.1, 0.4]), (60.0, 1, true));
        assert_eq!(domain("https://example.com:3000/a"), "example.com");
    }

    #[test]
    fn defaults_and_custom_ranges_recover_to_the_configured_pacing() {
        for (random, expected) in [(0.0, 0.1), (0.5, 0.25), (1.0, 0.4)] {
            let (delay, failures, allowed) = update(0.1, 2, 200, random, [0.1, 0.4]);
            assert!((delay - expected).abs() < 1e-12);
            assert_eq!((failures, allowed), (0, true));
        }
        assert_eq!(update(0.0, 0, 200, 0.5, [0.0, 0.0]), (0.0, 0, true));
        assert_eq!(update(0.0, 0, 429, 0.5, [0.0, 0.0]), (0.2, 1, true));
        assert_eq!(update(0.0, 0, 200, 0.5, [1.0, 3.0]), (2.0, 0, true));
    }

    #[tokio::test(start_paused = true)]
    async fn first_request_is_immediate_then_same_domain_waits_within_default_range() {
        let limiter = Limiter::default();
        let started = Instant::now();
        limiter.wait("https://example.com/a", 1).await;
        assert_eq!(started.elapsed(), Duration::ZERO);
        limiter.wait("https://example.com/b", 1).await;
        assert!(started.elapsed() >= Duration::from_millis(100));
        assert!(started.elapsed() <= Duration::from_millis(401));
        let other_started = Instant::now();
        limiter.wait("https://other.example/a", 1).await;
        assert_eq!(other_started.elapsed(), Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_waits_are_bounded_by_domain_level_and_worker_count() {
        let limiter = Limiter::new(200, 200);
        let url = "https://example.com/a";
        let started = Instant::now();
        limiter.wait(url, 4).await;
        assert_eq!(started.elapsed(), Duration::ZERO);
        for _ in 0..32 {
            limiter.wait(url, 4).await;
            limiter.finish(url, 200);
        }
        assert_eq!(started.elapsed(), Duration::from_millis(200));
        limiter.wait(url, 4).await;
        assert_eq!(started.elapsed(), Duration::from_millis(400));
        limiter.wait("https://other.example/a", 4).await;
        assert_eq!(started.elapsed(), Duration::from_millis(400));
        limiter.begin_level();
        limiter.wait(url, 4).await;
        assert_eq!(started.elapsed(), Duration::from_millis(600));
        limiter.wait(url, 1).await;
        limiter.wait(url, 1).await;
        assert_eq!(started.elapsed(), Duration::from_millis(1000));
    }

    #[tokio::test(start_paused = true)]
    async fn throttle_invalidates_queued_waits_even_after_a_sibling_succeeds() {
        for status in [429, 503] {
            let limiter = Limiter::new(200, 200);
            let url = "https://example.com/a";
            limiter.wait(url, 4).await;
            let started = Instant::now();
            let waiting = limiter.wait(url, 4);
            tokio::pin!(waiting);
            assert!(futures::poll!(&mut waiting).is_pending());
            tokio::time::advance(Duration::from_millis(100)).await;
            assert!(limiter.finish(url, status));
            assert!(limiter.finish(url, 200));
            waiting.await;
            assert!(started.elapsed() >= Duration::from_millis(400));
            let resumed = Instant::now();
            limiter.wait(url, 4).await;
            assert!(resumed.elapsed() >= Duration::from_millis(200));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn zero_pacing_keeps_backoff_and_waits_are_cancellable() {
        let limiter = Limiter::new(0, 0);
        let started = Instant::now();
        limiter.wait("https://example.com/a", 1).await;
        limiter.wait("https://example.com/b", 1).await;
        assert_eq!(started.elapsed(), Duration::ZERO);
        assert!(limiter.finish("https://example.com/b", 429));
        let waiting = limiter.wait("https://example.com/c", 1);
        assert!(
            tokio::time::timeout(Duration::from_millis(10), waiting)
                .await
                .is_err()
        );
        limiter.wait("https://example.com/c", 1).await;
        assert!(started.elapsed() >= Duration::from_millis(150));
        assert!(started.elapsed() <= Duration::from_millis(251));
    }
}

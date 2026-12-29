//! Bounded concurrent discovery checks with cancellable QPS pacing.
use crate::{
    http::{FetchTextOptions, FetchTextResult, Method},
    seed::Options,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::{
    sync::{Mutex, atomic::AtomicBool},
    time::{Duration, Instant},
};
pub fn run(urls: Vec<String>, options: &Options, cancelled: &AtomicBool) -> Result<Vec<Value>> {
    let client = crate::discovery_io::client(options.network_policy)?;
    checks(urls, options, cancelled, async |url, opts| {
        crate::discovery_io::fetch(&client, url, opts, cancelled).await
    })
}
pub fn checks(
    urls: Vec<String>,
    options: &Options,
    cancelled: &AtomicBool,
    fetch: impl AsyncFn(&str, &FetchTextOptions) -> Result<FetchTextResult>,
) -> Result<Vec<Value>> {
    ensure!(
        options.concurrency > 0,
        "Discovery concurrency must be positive"
    );
    ensure!(
        options.hits_per_sec.is_finite(),
        "Discovery hitsPerSec must be finite"
    );
    if !options.respect_robots && !options.live_check && !options.extract_head {
        return Ok(urls
            .into_iter()
            .map(|url| json!({"url":url,"status":"unknown"}))
            .collect());
    }
    if options.live_check || options.extract_head {
        let pending_limit = options.concurrency.saturating_mul(100).max(1000);
        ensure!(
            urls.len() <= options.concurrency.saturating_add(pending_limit),
            "Queue full ({pending_limit} items). Consider reducing concurrency or implementing upstream throttling."
        );
    }

    let epoch = Instant::now();
    let now = || 100000 + epoch.elapsed().as_millis() as u64;
    let last_start = tokio::sync::Mutex::new(None::<u64>);
    let domains = Mutex::new(crate::discovery_pacing::DomainPacing::default());
    let interval = if options.hits_per_sec > 0.0 {
        (1000.0 / options.hits_per_sec).ceil() as u64
    } else {
        0
    };
    let sleep = async |ms: u64| {
        if ms > 0 {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
    };
    let admit = async || {
        let mut last = last_start.lock().await;
        if let Some(time) = *last {
            sleep(time.saturating_add(interval).saturating_sub(now())).await;
        }
        *last = Some(now());
    };
    let paced = async |url: &str, timeout_ms: u64, delay: Option<f64>| -> Result<FetchTextResult> {
        let host = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
            .unwrap_or_default();
        let initial = now();
        let wait = {
            let mut policy = domains.lock().unwrap();
            policy.set_delay(&host, delay);
            policy.global_wait(initial, interval)
        };
        sleep(wait).await;
        let wait = domains.lock().unwrap().domain_wait(&host, initial);
        sleep(wait).await;
        let result = fetch(
            url,
            &FetchTextOptions {
                network_policy: options.network_policy,
                method: Method::Head,
                timeout_ms,
                ..Default::default()
            },
        )
        .await;
        domains.lock().unwrap().complete(&host, now());
        result
    };
    crate::discovery_io::drive(
        cancelled,
        crate::discovery_io::ordered(urls, options.concurrency, async |url: String| {
            if options.live_check || options.extract_head {
                admit().await;
            }
            let url = url.as_str();
            let mut status = "unknown";
            let (allowed, delay) = if options.respect_robots {
                crate::robots::check_async(url, &options.user_agent, options.network_policy, &fetch)
                    .await
            } else {
                (true, None)
            };
            if !allowed {
                return json!({"url":url,"status":"not_valid"});
            }
            if options.respect_robots
                && (options.live_check || options.extract_head)
                && let Ok(response) = paced(url, options.request_timeout_ms, delay).await
                && response.headers.iter().any(|(k, v)| {
                    k.eq_ignore_ascii_case("x-robots-tag")
                        && (v.to_ascii_lowercase().contains("noindex")
                            || v.to_ascii_lowercase().contains("nofollow"))
                })
            {
                status = "not_valid";
            }
            if options.live_check && status != "not_valid" {
                status = if paced(
                    url,
                    if options.request_timeout_ms > 0 {
                        options.request_timeout_ms
                    } else {
                        5000
                    },
                    delay,
                )
                .await
                .is_ok_and(|r| (200..300).contains(&r.status))
                {
                    "valid"
                } else {
                    "not_valid"
                };
            }
            json!({"url":url,"status":status})
        }),
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    #[test]
    fn honors_concurrency_above_sixty_four() {
        let gate = tokio::sync::Barrier::new(80);
        let fetch = async |_: &str, _: &FetchTextOptions| {
            tokio::time::timeout(Duration::from_secs(5), gate.wait())
                .await
                .unwrap();
            Ok(FetchTextResult {
                content: String::new(),
                content_type: None,
                headers: Default::default(),
                status: 200,
                final_url: None,
                response_time_ms: 0,
            })
        };
        let options = Options {
            concurrency: 80,
            live_check: true,
            respect_robots: false,
            hits_per_sec: 0.0,
            ..Default::default()
        };
        let rows = checks(
            (0..80).map(|i| format!("https://fixture-{i}/")).collect(),
            &options,
            &AtomicBool::new(false),
            fetch,
        )
        .unwrap();
        assert_eq!(rows.len(), 80);
        assert!(rows.iter().all(|row| row["status"] == "valid"));
    }

    #[test]
    fn overfull_discovery_queue_rejects_without_fetching() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/discovery-queue-contract.json"))
                .unwrap();
        for case in cases {
            let opts = Options {
                concurrency: case["concurrency"].as_u64().unwrap() as usize,
                live_check: true,
                ..Default::default()
            };
            let error = checks(
                vec!["https://fixture/".into(); case["submitted"].as_u64().unwrap() as usize],
                &opts,
                &AtomicBool::new(false),
                async |_, _| panic!("Rejected input must not fetch"),
            )
            .unwrap_err();
            assert_eq!(error.to_string(), case["error"].as_str().unwrap());
        }
    }
    #[test]
    fn robots_only_denial_and_crawl_delay() {
        let times = Mutex::new(vec![]);
        let fetch = async |url: &str, _: &FetchTextOptions| {
            let robots = url.ends_with("robots.txt");
            if !robots {
                assert!(!url.ends_with("blocked"));
                times.lock().unwrap().push(Instant::now());
            }
            Ok(FetchTextResult {
                content: if robots {
                    "User-agent: *\nDisallow: /blocked\nCrawl-delay: 0.02".into()
                } else {
                    String::new()
                },
                content_type: None,
                headers: Default::default(),
                status: 200,
                final_url: None,
                response_time_ms: 0,
            })
        };
        let mut opts = Options {
            respect_robots: true,
            live_check: false,
            extract_head: false,
            hits_per_sec: 0.0,
            concurrency: 2,
            ..Default::default()
        };
        let urls = vec![
            "https://fixture/allowed".into(),
            "https://fixture/blocked".into(),
        ];
        let rows = checks(urls.clone(), &opts, &AtomicBool::new(false), fetch).unwrap();
        assert_eq!(rows[0]["status"], "unknown");
        assert_eq!(rows[1]["status"], "not_valid");
        assert!(times.lock().unwrap().is_empty());
        opts.live_check = true;
        checks(urls, &opts, &AtomicBool::new(false), fetch).unwrap();
        let times = times.into_inner().unwrap();
        assert_eq!(times.len(), 2);
        assert!(times[1].duration_since(times[0]) >= Duration::from_millis(18));
    }
    #[test]
    fn bounds_concurrency_paces_and_preserves_order() {
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let starts = Mutex::new(vec![]);
        let opts = Options {
            concurrency: 2,
            hits_per_sec: 100.0,
            live_check: true,
            respect_robots: false,
            ..Default::default()
        };
        let rows = checks(
            (0..4).map(|i| format!("https://fixture/{i}")).collect(),
            &opts,
            &AtomicBool::new(false),
            async |url, _| {
                let n = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(n, Ordering::SeqCst);
                starts.lock().unwrap().push(Instant::now());
                tokio::time::sleep(Duration::from_millis(35)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                Ok(FetchTextResult {
                    content: String::new(),
                    content_type: None,
                    headers: Default::default(),
                    status: if url.ends_with('2') { 404 } else { 200 },
                    final_url: None,
                    response_time_ms: 35,
                })
            },
        )
        .unwrap();
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert_eq!(rows[2]["status"], "not_valid");
        assert_eq!(rows[3]["url"], "https://fixture/3");
        let starts = starts.into_inner().unwrap();
        assert_eq!(starts.len(), 4);
        assert!(starts[1].duration_since(starts[0]) >= Duration::from_millis(8));
    }
}

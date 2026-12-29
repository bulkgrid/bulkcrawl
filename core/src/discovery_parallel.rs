//! Ordered results from bounded native discovery fetches.
use crate::{
    discovery_io as io,
    http::{FetchTextOptions, FetchTextResult},
};
use anyhow::Result;
use std::sync::atomic::AtomicBool;
type Jobs = Vec<(String, FetchTextOptions)>;
pub fn fetch(
    jobs: Jobs,
    concurrency: usize,
    cancelled: &AtomicBool,
) -> Vec<Result<FetchTextResult>> {
    batch(jobs, concurrency, cancelled, false)
}
pub fn fetch_heads(
    jobs: Jobs,
    concurrency: usize,
    cancelled: &AtomicBool,
) -> Vec<Result<FetchTextResult>> {
    batch(jobs, concurrency, cancelled, true)
}
fn batch(
    jobs: Jobs,
    concurrency: usize,
    cancelled: &AtomicBool,
    heads: bool,
) -> Vec<Result<FetchTextResult>> {
    let count = jobs.len();
    let result = io::drive(cancelled, async {
        let policy = jobs.first().and_then(|(_, opts)| opts.network_policy);
        anyhow::ensure!(
            jobs.iter().all(|(_, opts)| opts.network_policy == policy),
            "Cannot share a discovery connection pool between network policies"
        );
        let client = io::client(policy)?;
        let request = async |url: &str, opts: &FetchTextOptions| {
            io::fetch(&client, url, opts, cancelled).await
        };
        Ok::<_, anyhow::Error>(
            run(jobs, concurrency, async |url, opts| {
                if heads {
                    follow_head_redirects(url, opts, &request).await
                } else {
                    request(url, opts).await
                }
            })
            .await,
        )
    })
    .and_then(|r| r);
    result.unwrap_or_else(|e| (0..count).map(|_| Err(anyhow::anyhow!("{e}"))).collect())
}
async fn run(
    jobs: Jobs,
    concurrency: usize,
    fetch: impl AsyncFn(&str, &FetchTextOptions) -> Result<FetchTextResult>,
) -> Vec<Result<FetchTextResult>> {
    io::ordered(jobs, concurrency, async |(url, opts)| {
        fetch(&url, &opts).await
    })
    .await
}
async fn follow_head_redirects(
    url: &str,
    options: &FetchTextOptions,
    fetch: impl AsyncFn(&str, &FetchTextOptions) -> Result<FetchTextResult>,
) -> Result<FetchTextResult> {
    let mut current = url.to_owned();
    for redirect in 0..=5 {
        let mut response = fetch(&current, options).await?;
        if (300..400).contains(&response.status)
            && redirect < 5
            && let Some(next) = response
                .headers
                .get("location")
                .and_then(|location| url::Url::parse(&current).ok()?.join(location).ok())
        {
            current = next.to_string();
            continue;
        }
        response.final_url = Some(current);
        return Ok(response);
    }
    unreachable!()
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::atomic::Ordering, time::Duration};
    #[tokio::test]
    async fn honors_concurrency_above_sixty_four() {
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
        let rows = run(
            (0..80)
                .map(|i| (format!("https://fixture/{i}"), Default::default()))
                .collect(),
            80,
            fetch,
        )
        .await;
        assert_eq!(rows.len(), 80);
        assert!(rows.iter().all(Result::is_ok));
    }

    #[tokio::test]
    async fn metadata_redirects_resolve_relative_locations_and_stop_at_five() {
        let seen = std::sync::Mutex::new(vec![]);
        let response = follow_head_redirects(
            "https://fixture/start",
            &Default::default(),
            async |url, _| {
                let mut seen = seen.lock().unwrap();
                seen.push(url.to_owned());
                Ok(FetchTextResult {
                    content: String::new(),
                    content_type: None,
                    headers: std::collections::BTreeMap::from([(
                        "location".into(),
                        format!("/hop{}", seen.len()),
                    )]),
                    status: 302,
                    final_url: None,
                    response_time_ms: 0,
                })
            },
        )
        .await
        .unwrap();
        assert_eq!(seen.lock().unwrap().len(), 6);
        assert_eq!(response.final_url.as_deref(), Some("https://fixture/hop5"));
        assert_eq!(response.status, 302);
    }
    #[tokio::test]
    async fn slow_first_job_does_not_block_later_jobs() {
        let event = tokio::sync::Notify::new();
        let results = run(
            (0..3)
                .map(|i| (i.to_string(), Default::default()))
                .collect(),
            2,
            async |url, _| {
                if url == "0" {
                    tokio::time::timeout(Duration::from_secs(2), event.notified())
                        .await
                        .unwrap();
                }
                if url == "2" {
                    event.notify_one();
                }
                anyhow::bail!("expected fixture error {url}")
            },
        )
        .await;
        assert!(results.iter().all(Result::is_err));
        assert!(results[0].as_ref().unwrap_err().to_string().ends_with('0'));
    }
    #[tokio::test]
    async fn overlaps_and_preserves_order_and_errors() {
        use std::sync::atomic::AtomicUsize;
        let active = AtomicUsize::new(0);
        let peak = AtomicUsize::new(0);
        let rows = run(
            (0..5)
                .map(|i| (i.to_string(), Default::default()))
                .collect(),
            2,
            async |url, _| {
                let n = active.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(n, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(10)).await;
                active.fetch_sub(1, Ordering::SeqCst);
                if url == "2" {
                    anyhow::bail!("fixture failure")
                }
                Ok(FetchTextResult {
                    content: url.into(),
                    content_type: None,
                    headers: Default::default(),
                    status: 200,
                    final_url: None,
                    response_time_ms: 0,
                })
            },
        )
        .await;
        assert_eq!(peak.load(Ordering::SeqCst), 2);
        assert!(rows[2].is_err());
        assert_eq!(rows[4].as_ref().unwrap().content, "4");
    }
}

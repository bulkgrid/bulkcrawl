//! Completion-order scheduling with reference retry priority and starvation prevention.
use crate::{CrawlResult, memory::Gate};
use anyhow::Result;
use futures::{StreamExt, stream::FuturesUnordered};
use std::{collections::VecDeque, future::Future, sync::Arc, time::Instant};
use tokio::sync::mpsc;

struct Pending {
    url: String,
    retries: usize,
    enqueued: Instant,
}
fn priority(wait: f64, retries: usize, fairness: f64) -> f64 {
    if wait > fairness {
        -wait
    } else {
        retries as f64
    }
}
fn take(queue: &mut VecDeque<Pending>, fairness: f64) -> Pending {
    // Both initial jobs and retries are appended in enqueue order. A fresh
    // head is already the oldest and has the best possible retry priority.
    if queue[0].retries == 0 {
        return queue.pop_front().unwrap();
    }
    let now = Instant::now();
    let index = queue
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            priority(
                now.duration_since(a.enqueued).as_secs_f64(),
                a.retries,
                fairness,
            )
            .total_cmp(&priority(
                now.duration_since(b.enqueued).as_secs_f64(),
                b.retries,
                fairness,
            ))
        })
        .unwrap()
        .0;
    queue.remove(index).unwrap()
}
fn pending(urls: Vec<String>) -> VecDeque<Pending> {
    let now = Instant::now();
    urls.into_iter()
        .map(|url| Pending {
            url,
            retries: 0,
            enqueued: now,
        })
        .collect()
}

/// Independent HTTP workers can fetch and parse in parallel without a
/// per-page spawn or an extra wakeup on the task driving the queue.
pub async fn run_workers<F, Fut>(
    urls: Vec<String>,
    limit: usize,
    fairness: f64,
    gate: Arc<Gate>,
    execute: F,
    sender: mpsc::Sender<CrawlResult>,
) -> Result<()>
where
    F: Fn(String) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Option<CrawlResult>> + Send,
{
    let count = limit.min(urls.len());
    let queue = Arc::new(std::sync::Mutex::new(pending(urls)));
    let mut workers = tokio::task::JoinSet::new();
    for _ in 0..count {
        let (gate, queue, sender, execute) =
            (gate.clone(), queue.clone(), sender.clone(), execute.clone());
        workers.spawn(async move {
            loop {
                let mut item = {
                    let mut queue = queue.lock().unwrap();
                    if queue.is_empty() {
                        break;
                    }
                    take(&mut queue, fairness)
                };
                gate.admit().await?;
                if let Some(result) = execute(item.url.clone()).await {
                    if sender.send(result).await.is_err() {
                        break;
                    }
                } else {
                    item.retries += 1;
                    item.enqueued = Instant::now();
                    queue.lock().unwrap().push_back(item);
                }
            }
            Ok::<_, anyhow::Error>(())
        });
    }
    while let Some(done) = workers.join_next().await {
        done??;
    }
    Ok(())
}

pub async fn run<F, Fut>(
    urls: Vec<String>,
    limit: usize,
    fairness: f64,
    gate: Arc<Gate>,
    execute: F,
    sender: mpsc::Sender<CrawlResult>,
) -> Result<()>
where
    F: Fn(String) -> Fut,
    Fut: Future<Output = Option<CrawlResult>>,
{
    let mut queue = pending(urls);
    let mut active = FuturesUnordered::new();
    loop {
        if active.is_empty() && queue.is_empty() {
            return Ok(());
        }
        tokio::select! {
            admission = gate.admit(), if !queue.is_empty() && active.len() < limit => {
                admission?;
                let item = take(&mut queue, fairness);
                let future = execute(item.url.clone());
                active.push(async move { (item, future.await) });
            }
            Some((mut item, result)) = active.next(), if !active.is_empty() => {
                if let Some(result) = result {
                    if sender.send(result).await.is_err() { return Ok(()); }
                } else {
                    item.retries += 1;
                    item.enqueued = Instant::now();
                    queue.push_back(item);
                }
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn retry_priority_and_starvation() {
        assert_eq!(priority(600.0, 2, 600.0), 2.0);
        assert_eq!(priority(601.0, 2, 600.0), -601.0);
        let now = Instant::now();
        let mut queue = VecDeque::from([
            Pending {
                url: "retry".into(),
                retries: 1,
                enqueued: now,
            },
            Pending {
                url: "new".into(),
                retries: 0,
                enqueued: now,
            },
            Pending {
                url: "old".into(),
                retries: 3,
                enqueued: now - std::time::Duration::from_secs(602),
            },
        ]);
        assert_eq!(take(&mut queue, 600.0).url, "old");
        assert_eq!(take(&mut queue, 600.0).url, "new");
        assert_eq!(take(&mut queue, 600.0).url, "retry");
    }
    #[tokio::test]
    async fn workers_retry_without_losing_results_or_exceeding_limit() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let attempts = Arc::new(AtomicUsize::new(0));
        let active = Arc::new(AtomicUsize::new(0));
        let counter = attempts.clone();
        let (sender, mut receiver) = mpsc::channel(24);
        run_workers(
            (0..24).map(|id| id.to_string()).collect(),
            4,
            600.0,
            Gate::new(Default::default()).unwrap(),
            move |url| {
                let active = active.clone();
                let attempt = counter.fetch_add(1, Ordering::Relaxed);
                async move {
                    assert!(active.fetch_add(1, Ordering::SeqCst) < 4);
                    tokio::task::yield_now().await;
                    active.fetch_sub(1, Ordering::SeqCst);
                    (attempt >= 5).then(|| CrawlResult::from_response(&url, Err("fixture".into())))
                }
            },
            sender,
        )
        .await
        .unwrap();
        let mut seen = std::collections::HashSet::new();
        while let Some(page) = receiver.recv().await {
            assert!(seen.insert(page.url));
        }
        assert_eq!(seen.len(), 24);
        assert_eq!(attempts.load(Ordering::Relaxed), 29);
    }
    #[tokio::test]
    async fn requeue_does_not_emit_or_lose_results() {
        let attempts = std::sync::atomic::AtomicUsize::new(0);
        let gate = Gate::new(Default::default()).unwrap();
        let (sender, mut receiver) = mpsc::channel(8);
        run(
            vec!["https://fixture/".into()],
            2,
            600.0,
            gate,
            |url| {
                let attempt = attempts.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                async move {
                    if attempt < 2 {
                        None
                    } else {
                        Some(CrawlResult::from_response(&url, Err("fixture".into())))
                    }
                }
            },
            sender,
        )
        .await
        .unwrap();
        assert!(receiver.recv().await.is_some());
        assert!(receiver.recv().await.is_none());
        assert_eq!(attempts.load(std::sync::atomic::Ordering::Relaxed), 3);
    }
}

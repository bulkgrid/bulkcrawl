//! Per-client task numbering shared by single, batch and deep requests.
use std::{
    collections::HashMap,
    sync::{
        Arc, LazyLock, Mutex, Weak,
        atomic::{AtomicU64, Ordering},
    },
};
static CLIENTS: LazyLock<Mutex<HashMap<u64, Weak<AtomicU64>>>> = LazyLock::new(Default::default);
static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);
pub struct Scheduling {
    pub(crate) pool: Arc<crate::pool::Pool>,
    pub(crate) http: Arc<bulkcrawl_core::http::ConnectionPool>,
    pub permits: tokio::sync::Semaphore,
}
static SCHEDULERS: LazyLock<Mutex<HashMap<u64, Arc<Scheduling>>>> = LazyLock::new(Default::default);
pub fn scheduling(id: Option<u64>, limit: usize) -> Arc<Scheduling> {
    let create = || {
        Arc::new(Scheduling {
            pool: Default::default(),
            http: Default::default(),
            permits: tokio::sync::Semaphore::new(limit),
        })
    };
    match id {
        Some(id) => SCHEDULERS
            .lock()
            .unwrap()
            .entry(id)
            .or_insert_with(create)
            .clone(),
        None => create(),
    }
}
pub async fn close_idle(id: u64) {
    let scheduler = SCHEDULERS.lock().unwrap().get(&id).cloned();
    if let Some(s) = scheduler {
        s.http.clear();
        s.pool.close_idle().await;
    }
}
pub struct State {
    pub id: u64,
    counter: Arc<AtomicU64>,
}
impl Default for State {
    fn default() -> Self {
        let id = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
        let counter = Arc::new(AtomicU64::new(1));
        CLIENTS.lock().unwrap().insert(id, Arc::downgrade(&counter));
        Self { id, counter }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        CLIENTS.lock().unwrap().remove(&self.id);
        SCHEDULERS.lock().unwrap().remove(&self.id);
    }
}
pub fn counter(id: Option<u64>) -> Arc<AtomicU64> {
    id.and_then(|id| CLIENTS.lock().unwrap().get(&id).and_then(Weak::upgrade))
        .unwrap_or_else(|| Arc::new(AtomicU64::new(1)))
}
impl State {
    pub fn next_task(&self) -> u64 {
        self.counter.fetch_add(1, Ordering::Relaxed)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn client_numbers_are_isolated_and_shared() {
        let a = State::default();
        let b = State::default();
        assert_eq!(a.next_task(), 1);
        assert_eq!(counter(Some(a.id)).fetch_add(1, Ordering::Relaxed), 2);
        assert_eq!(b.next_task(), 1);
    }
    #[tokio::test]
    async fn admission_is_shared_across_requests_and_released_on_cancel() {
        let client = State::default();
        let first = scheduling(Some(client.id), 1);
        let second = scheduling(Some(client.id), 1);
        assert!(Arc::ptr_eq(&first, &second));
        let permit = first.permits.acquire().await.unwrap();
        assert!(second.permits.try_acquire().is_err());
        drop(permit);
        assert!(second.permits.try_acquire().is_ok());
        let other = State::default();
        assert!(!Arc::ptr_eq(&first, &scheduling(Some(other.id), 1)));
        let id = client.id;
        drop(client);
        assert!(!SCHEDULERS.lock().unwrap().contains_key(&id));
    }
}

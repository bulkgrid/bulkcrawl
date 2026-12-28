//! Admission gating and pressure-timeout monitor. Reads system/cgroup memory in
//! Rust; policy is deterministic and separately tested from host observations.
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::watch;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub memory_threshold_percent: Option<f64>,
    pub critical_threshold_percent: Option<f64>,
    pub recovery_threshold_percent: Option<f64>,
    pub check_interval: f64,
    pub max_session_permit: usize,
    pub fairness_timeout: f64,
    pub memory_wait_timeout: Option<f64>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            memory_threshold_percent: None,
            critical_threshold_percent: None,
            recovery_threshold_percent: None,
            check_interval: 1.0,
            max_session_permit: 80,
            fairness_timeout: 600.0,
            memory_wait_timeout: Some(30.0),
        }
    }
}
impl Config {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.check_interval.is_finite() && self.check_interval > 0.0,
            "Memory checkInterval must be positive"
        );
        ensure!(
            self.max_session_permit > 0,
            "maxSessionPermit must be positive"
        );
        ensure!(
            self.memory_wait_timeout
                .is_none_or(|n| n.is_finite() && n >= 0.0),
            "memoryWaitTimeout must be nonnegative or null"
        );
        ensure!(
            self.fairness_timeout.is_finite() && self.fairness_timeout >= 0.0,
            "fairnessTimeout must be nonnegative"
        );
        for value in [
            self.memory_threshold_percent,
            self.critical_threshold_percent,
            self.recovery_threshold_percent,
        ]
        .into_iter()
        .flatten()
        {
            ensure!(
                value.is_finite() && (0.0..=100.0).contains(&value),
                "Memory thresholds must be between 0 and 100"
            );
        }
        Ok(())
    }
}
#[derive(Clone, Default)]
struct Snapshot {
    pressure: bool,
    critical: bool,
    error: Option<String>,
}
struct Policy {
    since: Option<Instant>,
}
impl Policy {
    fn update(
        &mut self,
        used: f64,
        enter: f64,
        recover: f64,
        now: Instant,
        limit: Option<f64>,
    ) -> Snapshot {
        if used >= enter {
            if self.since.is_none() {
                self.since = Some(now);
            }
        } else if self.since.is_some() && used <= recover {
            self.since = None;
        }
        let error = self
            .since
            .and_then(|start| {
                limit.filter(|seconds| now.duration_since(start).as_secs_f64() >= *seconds)
            })
            .map(|seconds| format!("Memory usage exceeded threshold for {seconds} seconds"));
        Snapshot {
            pressure: self.since.is_some(),
            critical: false,
            error,
        }
    }
}
pub struct Gate {
    config: Config,
    state: watch::Sender<Snapshot>,
}
impl Gate {
    pub fn new(config: Config) -> Result<Arc<Self>> {
        config.validate()?;
        let (state, _) = watch::channel(Snapshot::default());
        Ok(Arc::new(Self { config, state }))
    }
    pub fn pressure(&self) -> bool {
        self.state.borrow().pressure
    }
    pub fn critical(&self) -> bool {
        self.state.borrow().critical
    }
    pub async fn admit(&self) -> Result<()> {
        {
            let state = self.state.borrow();
            if !state.pressure && state.error.is_none() {
                return Ok(());
            }
        }
        let mut state = self.state.subscribe();
        loop {
            {
                let value = state.borrow_and_update();
                if let Some(error) = &value.error {
                    anyhow::bail!("{error}");
                }
                if !value.pressure {
                    return Ok(());
                }
            }
            if state.changed().await.is_err() {
                return Ok(());
            }
        }
    }
    pub async fn monitor(&self) -> Result<()> {
        let mut system = sysinfo::System::new();
        let mut policy = Policy { since: None };
        loop {
            #[allow(unused_mut)]
            system.refresh_memory();
            let host_total = system.total_memory();
            #[allow(unused_mut)]
            let mut total = host_total;
            let mut available = system.available_memory();
            #[allow(unused_mut)]
            let mut container = false;
            #[cfg(target_os = "linux")]
            for (current, limit) in [
                ("/sys/fs/cgroup/memory.current", "/sys/fs/cgroup/memory.max"),
                (
                    "/sys/fs/cgroup/memory/memory.usage_in_bytes",
                    "/sys/fs/cgroup/memory/memory.limit_in_bytes",
                ),
            ] {
                let parse = |path| {
                    std::fs::read_to_string(path)
                        .ok()?
                        .trim()
                        .parse::<u64>()
                        .ok()
                };
                if let (Some(current), Some(limit)) = (parse(current), parse(limit))
                    && limit > 0
                    && limit <= host_total
                {
                    total = limit;
                    available = limit.saturating_sub(current);
                    container = true;
                    break;
                }
            }
            // The reference uses vm_stat's reclaimable-page calculation on macOS.
            #[cfg(target_os = "macos")]
            if let Ok(output) = std::process::Command::new("vm_stat").output()
                && output.status.success()
            {
                let text = String::from_utf8_lossy(&output.stdout);
                if let Some(value) = mac_available(&text) {
                    available = value;
                }
            }
            let used = if total > 0 {
                (100.0 * (1.0 - available as f64 / total as f64)).clamp(0.0, 100.0)
            } else {
                0.0
            };
            let mut snapshot = policy.update(
                used,
                self.config
                    .memory_threshold_percent
                    .unwrap_or(if container { 80.0 } else { 90.0 }),
                self.config
                    .recovery_threshold_percent
                    .unwrap_or(if container { 70.0 } else { 85.0 }),
                Instant::now(),
                self.config.memory_wait_timeout,
            );
            snapshot.critical = used
                >= self
                    .config
                    .critical_threshold_percent
                    .unwrap_or(if container { 90.0 } else { 95.0 });
            snapshot.pressure |= snapshot.critical;
            let error = snapshot.error.clone();
            self.state.send_replace(snapshot);
            if let Some(error) = error {
                anyhow::bail!("{error}");
            }
            tokio::time::sleep(Duration::from_secs_f64(self.config.check_interval)).await;
        }
    }
}
#[cfg(any(target_os = "macos", test))]
fn mac_available(text: &str) -> Option<u64> {
    let header = text.lines().next()?;
    let size = header
        .split("page size of ")
        .nth(1)
        .and_then(|s| s.split_whitespace().next())
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(16384);
    let mut count = 0u64;
    let mut found = false;
    for line in text.lines() {
        if [
            "Pages free:",
            "Pages inactive:",
            "Pages speculative:",
            "Pages purgeable:",
        ]
        .iter()
        .any(|prefix| line.trim().starts_with(prefix))
        {
            let value = line
                .split(':')
                .nth(1)?
                .trim()
                .trim_end_matches('.')
                .parse::<u64>()
                .ok()?;
            count = count.saturating_add(value);
            found = true;
        }
    }
    found.then(|| count.saturating_mul(size))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hysteresis_timeout_and_recovery() {
        let now = Instant::now();
        let mut policy = Policy { since: None };
        assert!(!policy.update(89.0, 90.0, 85.0, now, Some(2.0)).pressure);
        assert!(policy.update(91.0, 90.0, 85.0, now, Some(2.0)).pressure);
        assert!(
            policy
                .update(87.0, 90.0, 85.0, now + Duration::from_secs(2), Some(2.0))
                .error
                .is_some()
        );
        assert!(
            !policy
                .update(85.0, 90.0, 85.0, now + Duration::from_secs(3), Some(2.0))
                .pressure
        );
        assert!(
            policy
                .update(99.0, 90.0, 85.0, now + Duration::from_secs(500), None)
                .error
                .is_none()
        );
    }
    #[test]
    fn mac_reclaimable_pages() {
        assert_eq!(
            mac_available(
                "Mach Virtual Memory Statistics: (page size of 4096 bytes)\nPages free: 2.\nPages inactive: 3.\nPages speculative: 4.\nPages purgeable: 5.\n"
            ),
            Some(14 * 4096)
        );
    }
}

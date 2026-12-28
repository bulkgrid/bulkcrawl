//! Completion-based pacing matching the reference DomainRateLimiter.
use std::collections::HashMap;
#[derive(Default)]
pub struct DomainPacing {
    last_global: u64,
    last_domain: HashMap<String, u64>,
    delays: HashMap<String, u64>,
}
impl DomainPacing {
    pub fn set_delay(&mut self, domain: &str, seconds: Option<f64>) {
        let ms = (seconds.unwrap_or(0.0) * 1000.0).floor().max(0.0) as u64;
        if ms > 0 {
            self.delays.insert(domain.into(), ms);
        }
    }
    pub fn global_wait(&self, now: u64, interval: u64) -> u64 {
        if self.last_global == 0 {
            0
        } else {
            self.last_global
                .saturating_add(interval)
                .saturating_sub(now)
        }
    }
    pub fn domain_wait(&self, domain: &str, original_now: u64) -> u64 {
        self.last_domain
            .get(domain)
            .map(|last| {
                last.saturating_add(*self.delays.get(domain).unwrap_or(&0))
                    .saturating_sub(original_now)
            })
            .unwrap_or(0)
    }
    pub fn complete(&mut self, domain: &str, now: u64) {
        self.last_global = now;
        self.last_domain.insert(domain.into(), now);
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_reference_completion_pacing() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/discovery-pacing-contract.json"))
                .unwrap();
        for case in cases.as_array().unwrap() {
            let mut policy = DomainPacing::default();
            let interval = case["interval"].as_u64().unwrap();
            let mut now = 100000;
            let mut starts = vec![];
            for action in case["actions"].as_array().unwrap() {
                let domain = action["domain"].as_str().unwrap();
                policy.set_delay(domain, action["delay"].as_f64());
                let initial = now;
                now += policy.global_wait(initial, interval);
                now += policy.domain_wait(domain, initial);
                starts.push(now);
                now += action["duration"].as_u64().unwrap();
                policy.complete(domain, now);
            }
            assert_eq!(serde_json::json!(starts), case["starts"], "{case}");
        }
    }
}

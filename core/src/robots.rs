//! Uncached robots policy. Longest rule wins; allow wins ties.
use crate::http::{FetchTextOptions, FetchTextResult};
use anyhow::Result;
use std::{collections::BTreeMap, sync::atomic::AtomicBool};
#[derive(Default)]
struct Group {
    rules: Vec<(String, bool)>,
    delay: Option<f64>,
}
#[derive(Default)]
pub struct Robots {
    groups: BTreeMap<String, Group>,
}
fn agent(value: &str) -> String {
    value.split('/').next().unwrap_or("").trim().to_lowercase()
}
fn normalize(value: &str) -> String {
    let mut out = String::new();
    for byte in value.as_bytes() {
        if byte.is_ascii_alphanumeric() || b";/?:@&=+$,-_.!~*'()#%".contains(byte) {
            out.push(*byte as char)
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    let re = regex::Regex::new("%[a-fA-F0-9]{2}").unwrap();
    re.replace_all(&out, |m: &regex::Captures| {
        let byte = u8::from_str_radix(&m[0][1..], 16).unwrap();
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            (byte as char).to_string()
        } else {
            m[0].to_uppercase()
        }
    })
    .into_owned()
}
fn matches(pattern: &str, path: &str) -> bool {
    let anchored = pattern.ends_with('$');
    let pattern = if anchored {
        &pattern[..pattern.len() - 1]
    } else {
        pattern
    };
    let expression = format!(
        "^{}{}",
        pattern
            .split('*')
            .map(regex::escape)
            .collect::<Vec<_>>()
            .join(".*"),
        if anchored { "$" } else { "" }
    );
    regex::Regex::new(&expression).is_ok_and(|r| r.is_match(path))
}
impl Robots {
    pub fn parse(content: &str) -> Self {
        let mut result = Self::default();
        let mut agents = vec![];
        let mut new_group = true;
        for line in content.split(['\r', '\n']) {
            let Some((key, value)) = line.split('#').next().unwrap_or("").split_once(':') else {
                continue;
            };
            let key = key.trim().to_lowercase();
            let value = value.trim();
            match key.as_str() {
                "user-agent" => {
                    if new_group {
                        agents.clear()
                    };
                    if !value.is_empty() {
                        let ua = agent(value);
                        result.groups.entry(ua.clone()).or_default();
                        agents.push(ua);
                    }
                }
                "allow" | "disallow" => {
                    for ua in &agents {
                        let group = result.groups.entry(ua.clone()).or_default();
                        if !value.is_empty() {
                            group.rules.push((normalize(value), key == "allow"));
                        }
                    }
                }
                "crawl-delay" => {
                    if let Ok(delay) = if value.is_empty() {
                        Ok(0.0)
                    } else {
                        value.parse::<f64>()
                    } {
                        for ua in &agents {
                            result.groups.entry(ua.clone()).or_default().delay = Some(delay);
                        }
                    }
                }
                _ => {}
            }
            new_group = key != "user-agent";
        }
        result
    }
    pub fn check(&self, url: &str, ua: &str) -> (bool, Option<f64>) {
        let Some(group) = self.groups.get(&agent(ua)).or_else(|| self.groups.get("*")) else {
            return (true, None);
        };
        let Ok(url) = url::Url::parse(url) else {
            return (true, group.delay);
        };
        let path = normalize(&format!(
            "{}{}",
            url.path(),
            url.query().map(|q| format!("?{q}")).unwrap_or_default()
        ));
        let rule = group
            .rules
            .iter()
            .filter(|(pattern, _)| matches(pattern, &path))
            .max_by_key(|(pattern, allow)| (pattern.len(), *allow));
        (rule.is_none_or(|(_, allow)| *allow), group.delay)
    }
}
pub fn check_with(
    url: &str,
    ua: &str,
    fetch: impl Fn(&str, &FetchTextOptions) -> Result<FetchTextResult>,
) -> (bool, Option<f64>) {
    use futures_util::FutureExt;
    check_async(url, ua, None, async |url, opts| fetch(url, opts))
        .now_or_never()
        .expect("synchronous robots fetch")
}
pub(crate) async fn check_async(
    url: &str,
    ua: &str,
    network_policy: Option<crate::network::Policy>,
    fetch: impl AsyncFn(&str, &FetchTextOptions) -> Result<FetchTextResult>,
) -> (bool, Option<f64>) {
    let Ok(parsed) = url::Url::parse(url) else {
        return (true, None);
    };
    let domain = parsed.host_str().unwrap_or("").trim_start_matches("www.");
    for scheme in ["https", "http"] {
        let source = if let Some(port) = parsed.port() {
            if scheme != parsed.scheme() {
                continue;
            }
            format!("{scheme}://{domain}:{port}/robots.txt")
        } else {
            format!("{scheme}://{domain}/robots.txt")
        };
        if let Ok(response) = fetch(
            &source,
            &FetchTextOptions {
                network_policy,
                timeout_ms: 10000,
                user_agent: Some(ua.into()),
                ..Default::default()
            },
        )
        .await
            && (200..300).contains(&response.status)
        {
            let robots = Robots::parse(&response.content);
            let (allowed, delay) = robots.check(url, ua);
            // Reference rules apply only on the robots document's origin.
            let same = parsed.scheme() == scheme && parsed.host_str() == Some(domain);
            return (if same { allowed } else { true }, delay);
        }
    }
    (true, None)
}
pub fn check(url: &str, ua: &str, cancelled: &AtomicBool) -> (bool, Option<f64>) {
    check_with(url, ua, |url, opts| {
        crate::http::fetch_text_content(url, opts, cancelled)
    })
}

/// Per-crawl cache and origin pacing, shared by HTTP requests, redirects and
/// rendered documents. Unlike the legacy discovery helper, it preserves the
/// exact origin (including www and non-default ports).
pub struct CrawlPolicy {
    respect: bool,
    minimum: std::time::Duration,
    origins: std::sync::Mutex<BTreeMap<String, std::sync::Arc<std::sync::Mutex<Origin>>>>,
}
struct Origin {
    rules: Option<(std::time::Instant, std::result::Result<Robots, ()>)>,
    next: std::time::Instant,
}
impl Origin {
    /// A wakeup is a chance to check again. Only an admitted request starts a delay.
    fn admit(
        &mut self,
        now: std::time::Instant,
        delay: std::time::Duration,
    ) -> Option<std::time::Instant> {
        if now < self.next {
            return Some(self.next);
        }
        self.next = now + delay;
        None
    }
}
impl CrawlPolicy {
    pub fn new(respect: bool, delay_ms: u64) -> Self {
        Self {
            respect,
            minimum: std::time::Duration::from_millis(delay_ms),
            origins: Default::default(),
        }
    }
    pub fn check(
        &self,
        url: &url::Url,
        options: &FetchTextOptions,
        cancelled: &AtomicBool,
        deadline: std::time::Instant,
    ) -> Result<()> {
        use anyhow::ensure;
        use std::{
            sync::atomic::Ordering,
            time::{Duration, Instant},
        };
        let ua = options.user_agent.as_deref().unwrap_or("Bulkcrawl/0.1");
        let key = format!("{}\n{ua}", url.origin().ascii_serialization());
        let entry = {
            let mut origins = self.origins.lock().unwrap();
            if !origins.contains_key(&key) {
                // Bounded cache, but never silently discard pacing for active origins.
                ensure!(origins.len() < 1024, "Crawl origin limit exceeded");
            }
            origins
                .entry(key)
                .or_insert_with(|| {
                    std::sync::Arc::new(std::sync::Mutex::new(Origin {
                        rules: None,
                        next: Instant::now(),
                    }))
                })
                .clone()
        };
        // A short polling lock keeps cancellation/deadlines bounded even when
        // another worker is fetching this origin's robots document.
        let lock = || -> Result<_> {
            loop {
                ensure!(
                    !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline,
                    "Crawl policy cancelled or timed out"
                );
                if let Ok(guard) = entry.try_lock() {
                    return Ok(guard);
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let mut origin = lock()?;
        let mut delay = self.minimum;
        if self.respect {
            if origin
                .rules
                .as_ref()
                .is_none_or(|(expires, _)| *expires <= Instant::now())
            {
                let mut robots_url = url.clone();
                robots_url.set_path("/robots.txt");
                robots_url.set_query(None);
                robots_url.set_fragment(None);
                let fetch = FetchTextOptions {
                    timeout_ms: deadline
                        .saturating_duration_since(Instant::now())
                        .as_millis()
                        .min(10_000) as u64,
                    user_agent: Some(ua.into()),
                    proxy: options.proxy.clone(),
                    connection_pool: options.connection_pool.clone(),
                    network_policy: options.network_policy,
                    public_only: options.public_only,
                    max_response_bytes: Some(512 * 1024),
                    ..Default::default()
                };
                let rules =
                    match crate::http::fetch_text_content(robots_url.as_str(), &fetch, cancelled) {
                        Ok(response) if (200..300).contains(&response.status) => {
                            Ok(Robots::parse(&response.content))
                        }
                        Ok(response)
                            if (400..500).contains(&response.status) && response.status != 429 =>
                        {
                            Ok(Robots::default())
                        }
                        _ => Err(()),
                    };
                let ttl = if rules.is_ok() { 900 } else { 30 };
                origin.rules = Some((Instant::now() + Duration::from_secs(ttl), rules));
            }
            let rules = origin
                .rules
                .as_ref()
                .unwrap()
                .1
                .as_ref()
                .map_err(|_| anyhow::anyhow!("Robots.txt unavailable; crawl refused"))?;
            let (allowed, robots_delay) = rules.check(url.as_str(), ua);
            ensure!(allowed, "Blocked by robots.txt");
            if let Some(seconds) = robots_delay.filter(|n| n.is_finite() && *n >= 0.0) {
                ensure!(
                    seconds <= 60.0,
                    "Robots crawl-delay exceeds the supported 60 seconds; crawl refused"
                );
                delay = delay.max(Duration::from_secs_f64(seconds));
            }
        }
        ensure!(
            Instant::now() < deadline,
            "Crawl delay exceeds the request deadline"
        );
        while let Some(slot) = origin.admit(Instant::now(), delay) {
            ensure!(slot < deadline, "Crawl delay exceeds the request deadline");
            drop(origin);
            while Instant::now() < slot {
                ensure!(
                    !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline,
                    "Crawl policy cancelled or timed out"
                );
                std::thread::sleep(
                    slot.saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(20)),
                );
            }
            // A sibling may have started while this worker was asleep.
            origin = lock()?;
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delayed_wakeups_do_not_compress_the_next_crawl_delay() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let delay = Duration::from_millis(200);
        let mut origin = Origin {
            rules: None,
            next: start,
        };
        assert_eq!(origin.admit(start, delay), None);
        let ready = start + delay;
        assert_eq!(origin.admit(start, delay), Some(ready));
        assert_eq!(origin.admit(start, delay), Some(ready));
        let late = ready + Duration::from_millis(60);
        assert_eq!(origin.admit(late, delay), None);
        assert_eq!(origin.admit(ready + delay, delay), Some(late + delay));
        assert_eq!(origin.admit(late + delay, delay), None);
    }
    #[test]
    fn encoded_unreserved_paths_and_empty_specific_groups() {
        let robots = Robots::parse(
            "User-agent: *\nDisallow: /private\nDisallow: /a%2fb\nUser-agent: EmptyBot\nDisallow:\n",
        );
        assert!(
            !robots
                .check("https://example.com/%70rivate", "Bulkcrawl/0.1")
                .0
        );
        assert!(!robots.check("https://example.com/a%2Fb", "Bulkcrawl/0.1").0);
        assert!(robots.check("https://example.com/a/b", "Bulkcrawl/0.1").0);
        assert!(robots.check("https://example.com/private", "EmptyBot/1").0);
    }
    #[test]
    fn reference_rules() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/robots-contract.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let (allowed, delay) = Robots::parse(case["text"].as_str().unwrap())
                .check(case["url"].as_str().unwrap(), case["ua"].as_str().unwrap());
            assert_eq!(
                serde_json::json!({"allowed":allowed,"delay":delay}),
                case["expected"],
                "{case}"
            );
        }
    }
}

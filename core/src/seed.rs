//! Domain discovery over an injectable transport. Source ordering, filtering,
//! and statistics follow UrlDiscoveryService rather than the sorted map API.
use crate::{
    http::{FetchTextOptions, FetchTextResult, Method},
    urls::{NormalizeOptions, matches_url_path_filters, normalize_url},
};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashSet, VecDeque},
    sync::{LazyLock, atomic::AtomicBool},
};
use url::Url;

#[derive(Clone, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub network_policy: Option<crate::network::Policy>,
    pub max_urls: Option<usize>,
    pub pattern: String,
    pub filter_nonsense_urls: bool,
    pub include_paths: Vec<String>,
    pub exclude_paths: Vec<String>,
    pub sources: Vec<String>,
    pub live_check: bool,
    pub respect_robots: bool,
    pub user_agent: String,
    pub request_timeout_ms: u64,
    pub concurrency: usize,
    pub hits_per_sec: f64,
    pub extract_head: bool,
    pub query: String,
    pub score_threshold: Option<f64>,
    pub bm25_use_stemming: bool,
    pub cc_force: bool,
    pub restrict_to_start_path: bool,
    pub path_scope: Option<String>,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            network_policy: None,
            max_urls: None,
            pattern: String::new(),
            filter_nonsense_urls: true,
            include_paths: vec![],
            exclude_paths: vec![],
            sources: vec!["sitemap".into()],
            live_check: false,
            respect_robots: true,
            user_agent: "*".into(),
            request_timeout_ms: 5000,
            concurrency: 1000,
            hits_per_sec: 5.0,
            extract_head: false,
            query: String::new(),
            score_threshold: None,
            bm25_use_stemming: false,
            cc_force: false,
            restrict_to_start_path: false,
            path_scope: None,
        }
    }
}
#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    sitemap_candidates: usize,
    sitemap_candidates_missing: usize,
    sitemap_expanded: usize,
    sitemap_fetch_failures: usize,
    cc_attempted: bool,
    cc_added: usize,
    total_discovered: usize,
}
#[derive(Serialize)]
pub struct Output {
    pub seeds: Vec<Value>,
    pub stats: Stats,
}
fn normalized(input: &str) -> Option<String> {
    normalize_url(
        input,
        &NormalizeOptions {
            strip_trailing_slash: Some(true),
            tracking_param_prefixes: Some(vec!["utm_".into()]),
            tracking_params: Some(vec!["gclid".into(), "fbclid".into()]),
            ..Default::default()
        },
    )
}
fn canonical(input: &str, cache: &crate::discovery_cache::Cache) -> Option<String> {
    let base = normalized(input)?;
    if let Some(cached) = cache.get("head_html", input) {
        let regex = regex::Regex::new(
            r#"(?i)<link[^>]+rel=["']canonical["'][^>]*href=["']([^"']+)["'][^>]*>"#,
        )
        .unwrap();
        if let Some(value) = cached["head"]
            .as_str()
            .and_then(|html| regex.captures(html))
            && let Some(value) = Url::parse(&base)
                .ok()
                .and_then(|u| u.join(&value[1]).ok())
                .and_then(|u| normalized(u.as_str()))
        {
            return Some(value);
        }
    }
    Some(base)
}
fn scope(value: &str) -> Option<String> {
    let value = value.trim_end_matches('/');
    if value.is_empty() {
        None
    } else {
        Some(if value.starts_with('/') {
            value.into()
        } else {
            format!("/{value}")
        })
    }
}
fn in_scope(input: &str, domain: &str, path: &Option<String>) -> bool {
    let Some(path) = path else {
        return true;
    };
    let Ok(url) = Url::parse(input) else {
        return false;
    };
    let host = url.host_str().unwrap_or("").trim_start_matches("www.");
    let domain = domain.trim_start_matches("www.");
    (host == domain || host.ends_with(&format!(".{domain}")))
        && (url.path().trim_end_matches('/') == path || url.path().starts_with(&format!("{path}/")))
}
fn globs(pattern: &str) -> Vec<regex::Regex> {
    pattern
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|glob| {
            let mut out = String::from("^");
            for c in glob.chars() {
                match c {
                    '*' => out.push_str(".*"),
                    '?' => out.push('.'),
                    _ => out.push_str(&regex::escape(&c.to_string())),
                }
            }
            out.push('$');
            regex::Regex::new(&out).ok()
        })
        .collect()
}
fn nonsense(input: &str) -> bool {
    let Ok(url) = Url::parse(input) else {
        return false;
    };
    let path = url.path().to_lowercase();
    if [
        "robots.txt",
        "sitemap.xml",
        "sitemap_index.xml",
        "ads.txt",
        "humans.txt",
        "security.txt",
        "crossdomain.xml",
        "browserconfig.xml",
        "manifest.json",
        "apple-app-site-association",
        "favicon.ico",
        "apple-touch-icon.png",
        "android-chrome-192x192.png",
    ]
    .iter()
    .any(|name| path.ends_with(&format!("/{name}")))
    {
        return true;
    }
    if path.contains("/sitemap")
        && [".xml", ".xml.gz", ".txt"]
            .iter()
            .any(|ext| path.ends_with(ext))
    {
        return true;
    }
    if path.split('/').any(|part| {
        part.starts_with('.')
            || [
                "admin", "login", "signin", "signup", "register", "checkout", "cart", "account",
                "profile", "search", "404", "error",
            ]
            .contains(&part)
    }) {
        return true;
    }
    if [
        "wp-admin",
        "wp-includes",
        "wp-content/uploads",
        "cgi-bin",
        "scripts",
        "includes",
    ]
    .iter()
    .any(|part| path.starts_with(&format!("/{part}")) || path.contains(&format!("/{part}/")))
    {
        return true;
    }
    let lower = input.to_lowercase();
    ["?print=", "&print=", "/print/", "_print."]
        .iter()
        .any(|s| lower.contains(s))
}
pub fn llms_urls(content: &str, base: &str, limit: usize) -> Vec<String> {
    let mut found = vec![];
    let mut seen = HashSet::new();
    for (pattern, skip_image) in [
        (r"\[[^\]]*\]\(\s*(<?[^\s)>]+>?).*?\)", true),
        (r"(?m)^\s*\[[^\]]+\]:\s*(<?[^\s>]+>?)", false),
        (r"<(https?://[^\s>]+)>", false),
    ] {
        for cap in regex::Regex::new(pattern).unwrap().captures_iter(content) {
            if found.len() >= limit {
                return found;
            }
            let all = cap.get(0).unwrap();
            if skip_image && all.start() > 0 && content.as_bytes()[all.start() - 1] == b'!' {
                continue;
            }
            let href = cap[1].trim().trim_start_matches('<').trim_end_matches('>');
            if href.is_empty() || href.starts_with('#') {
                continue;
            }
            if let Some(mut url) = Url::parse(base).ok().and_then(|u| u.join(href).ok()) {
                if !["http", "https"].contains(&url.scheme()) {
                    continue;
                }
                url.set_fragment(None);
                let url = url.to_string();
                if seen.insert(url.clone()) {
                    found.push(url);
                }
            }
        }
    }
    found
}
/// The public client's default RobotsService has respectRobotsTxt=false.
/// `robots_allowed` allows the configured service to enforce its policy.
pub fn discover(
    input: &str,
    opts: &Options,
    fetch: impl FnMut(&str, &FetchTextOptions) -> Result<FetchTextResult>,
    robots_allowed: impl FnMut(&str, &str) -> bool,
) -> Result<Output> {
    discover_inner(input, opts, fetch, robots_allowed, None, None)
}

type SeedChecker<'a> = &'a mut dyn FnMut(Vec<String>, &Options) -> Result<Vec<Value>>;

pub fn validate_source(source: &str) -> Result<()> {
    ensure!(
        matches!(source, "sitemap" | "llms_txt" | "cc"),
        "Unknown seeding source. Expected sitemap, llms_txt or cc"
    );
    Ok(())
}

fn discover_inner(
    input: &str,
    opts: &Options,
    mut fetch: impl FnMut(&str, &FetchTextOptions) -> Result<FetchTextResult>,
    mut robots_allowed: impl FnMut(&str, &str) -> bool,
    mut checker: Option<SeedChecker<'_>>,
    cancelled: Option<&AtomicBool>,
) -> Result<Output> {
    for source in &opts.sources {
        validate_source(source)?;
    }
    let cache = crate::discovery_cache::Cache::disabled();
    let input = input.trim().trim_end_matches('/');
    let parsed = Url::parse(if input.contains("://") { input } else { "" })
        .or_else(|_| Url::parse(&format!("https://{input}")))?;
    if let Some(policy) = opts.network_policy {
        policy.check_parsed(&parsed)?;
    }
    let domain = parsed.host_str().unwrap_or(input);
    // An explicit port belongs to the origin, including its robots and sitemap probes.
    let authority = &parsed[url::Position::BeforeHost..url::Position::AfterPort];
    let scheme = parsed.scheme();
    let schemes: &[&str] = if parsed.port().is_some() {
        std::slice::from_ref(&scheme)
    } else {
        &["https", "http"]
    };
    let origin = parsed.origin().ascii_serialization();
    let path = opts.path_scope.as_deref().and_then(scope).or_else(|| {
        opts.restrict_to_start_path
            .then(|| scope(parsed.path()))
            .flatten()
    });
    let mut sources = opts.sources.clone();
    if sources.is_empty() {
        sources.push("sitemap".into());
    }
    let mut urls = vec![];
    let mut seen_urls = HashSet::new();
    let mut stats = Stats::default();
    let patterns = globs(&opts.pattern);
    let timeout = if opts.request_timeout_ms > 0 {
        opts.request_timeout_ms
    } else {
        5000
    };
    let get = FetchTextOptions {
        network_policy: opts.network_policy,
        timeout_ms: timeout,
        ..Default::default()
    };
    let head = FetchTextOptions {
        network_policy: opts.network_policy,
        method: Method::Head,
        timeout_ms: 3000,
        ..Default::default()
    };
    if sources.iter().any(|s| s == "sitemap") {
        let mut candidates = vec![];
        for scheme in schemes {
            if let Ok(response) = fetch(&format!("{scheme}://{authority}/robots.txt"), &get)
                && (200..300).contains(&response.status)
            {
                for line in response.content.lines() {
                    if let Some((key, value)) = line.split_once(':')
                        && key.trim().eq_ignore_ascii_case("sitemap")
                    {
                        candidates.push(value.trim().to_owned());
                    }
                }
                break;
            }
        }
        for prefix in [None, path.as_deref()] {
            for scheme in schemes {
                for file in ["sitemap.xml", "sitemap_index.xml"] {
                    let candidate =
                        format!("{scheme}://{authority}{}/{file}", prefix.unwrap_or(""));
                    if fetch(&candidate, &head).is_ok_and(|r| (200..300).contains(&r.status)) {
                        candidates.push(candidate);
                    }
                }
            }
            if path.is_none() {
                break;
            }
        }
        let mut seen = HashSet::new();
        candidates.retain(|url| seen.insert(url.clone()));
        stats.sitemap_candidates = candidates.len();
        let mut queue: VecDeque<_> = candidates.into();
        let mut visited = HashSet::new();
        let mut expanded = HashSet::new();
        for _ in 0..=3 {
            if queue.is_empty() {
                break;
            }
            let batch = (0..opts.concurrency.max(1).min(queue.len()))
                .filter_map(|_| queue.pop_front())
                .collect::<Vec<_>>();
            let mut fetched = if let Some(cancelled) = cancelled {
                let jobs = batch
                    .iter()
                    .filter(|sm| !visited.contains(*sm))
                    .map(|sm| {
                        (
                            sm.clone(),
                            FetchTextOptions {
                                decompress_gzip: sm.ends_with(".gz"),
                                ..get.clone()
                            },
                        )
                    })
                    .collect::<Vec<_>>();
                let urls = jobs.iter().map(|(url, _)| url.clone()).collect::<Vec<_>>();
                urls.into_iter()
                    .zip(crate::discovery_parallel::fetch(
                        jobs,
                        opts.concurrency,
                        cancelled,
                    ))
                    .collect::<std::collections::HashMap<_, _>>()
            } else {
                Default::default()
            };
            for sm in batch {
                if !visited.insert(sm.clone()) {
                    continue;
                }
                let parsed = fetched
                    .remove(&sm)
                    .unwrap_or_else(|| {
                        fetch(
                            &sm,
                            &FetchTextOptions {
                                decompress_gzip: sm.ends_with(".gz"),
                                ..get.clone()
                            },
                        )
                    })
                    .ok()
                    .filter(|r| (200..300).contains(&r.status))
                    .and_then(|r| crate::sitemap::parse(&r.content));
                let Some(parsed) = parsed else {
                    stats.sitemap_fetch_failures += 1;
                    continue;
                };
                for url in parsed.urls {
                    if !patterns.is_empty() && !patterns.iter().any(|rx| rx.is_match(&url)) {
                        continue;
                    }
                    if !in_scope(&url, domain, &path) {
                        continue;
                    }
                    if expanded.insert(url.clone()) && seen_urls.insert(url.clone()) {
                        urls.push(url);
                    }
                }
                for url in parsed.nested {
                    if !visited.contains(&url) {
                        queue.push_back(url);
                    }
                }
            }
        }
        stats.sitemap_expanded = expanded.len();
    }
    if sources.iter().any(|s| s == "llms_txt") {
        let target = format!("{origin}/llms.txt");
        if !opts.respect_robots || robots_allowed(&target, &opts.user_agent) {
            let request = FetchTextOptions {
                user_agent: Some(opts.user_agent.clone()),
                accept: Some("text/plain, text/markdown;q=0.9, */*;q=0.1".into()),
                ..get.clone()
            };
            if let Ok(response) = fetch(&target, &request) {
                let kind = response.content_type.unwrap_or_default();
                let lower = response.content.to_ascii_lowercase();
                let text = ["text/plain", "text/markdown", "text/x-markdown"]
                    .iter()
                    .any(|t| kind.contains(t))
                    || ![
                        "<html", "<head", "<body", "<script", "<style", "<div", "<span",
                    ]
                    .iter()
                    .any(|tag| lower.contains(tag));
                if (200..300).contains(&response.status)
                    && text
                    && !kind.to_ascii_lowercase().contains("application/json")
                    && response.content.encode_utf16().count() <= 2_000_000
                    && response
                        .headers
                        .get("content-length")
                        .and_then(|s| s.parse::<usize>().ok())
                        .is_none_or(|n| n <= 2_000_000)
                {
                    for url in llms_urls(
                        &response.content,
                        response.final_url.as_deref().unwrap_or(&target),
                        opts.max_urls.unwrap_or(usize::MAX),
                    ) {
                        if seen_urls.insert(url.clone()) {
                            urls.push(url);
                        }
                    }
                }
            }
        }
    }
    if sources.iter().any(|s| s == "cc") && stats.sitemap_expanded == 0 {
        stats.cc_attempted = true;
        let index = if let Some(index) = cache
            .get("cc", "latest_cc_index")
            .and_then(|v| v.as_str().map(str::to_owned))
        {
            index
        } else {
            let response = fetch("https://index.commoncrawl.org/collinfo.json", &get)?;
            ensure!(
                (200..300).contains(&response.status),
                "Failed to fetch CC collinfo"
            );
            let info: Value = serde_json::from_str(&response.content)?;
            let index = info[0]["id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| anyhow::anyhow!("Invalid CC collinfo payload"))?
                .to_owned();
            cache.set(
                "cc",
                "latest_cc_index",
                json!(index),
                7.0 * 24.0 * 3600.0 * 1000.0,
            );
            index
        };
        // The reference's hash('*') is 0x2a.
        let key = format!("{index}_{domain}_2a");
        let cached = cache
            .get("cc_urls", &key)
            .filter(|v| !opts.cc_force && v.as_str().is_some_and(|s| !s.is_empty()));
        let (candidates, from_cache) = if let Some(cached) = cached {
            (
                cached
                    .as_str()
                    .unwrap()
                    .lines()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>(),
                true,
            )
        } else {
            let mut endpoint = Url::parse(&format!("https://index.commoncrawl.org/{index}-index"))?;
            endpoint
                .query_pairs_mut()
                .append_pair("url", &format!("*.{domain}/*"))
                .append_pair("output", "json");
            let candidates = fetch(endpoint.as_str(), &get)
                .ok()
                .filter(|r| (200..300).contains(&r.status))
                .map(|response| {
                    response
                        .content
                        .lines()
                        .filter_map(|line| {
                            serde_json::from_str::<Value>(line)
                                .ok()?
                                .get("url")?
                                .as_str()
                                .map(str::to_owned)
                        })
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default();
            (candidates, false)
        };
        let mut consumed_all = true;
        for url in &candidates {
            if seen_urls.insert(url.clone()) {
                urls.push(url.clone());
                stats.cc_added += 1;
            }
            if urls.len() >= opts.max_urls.unwrap_or(usize::MAX) {
                consumed_all = false;
                break;
            }
        }
        // Breaking the reference generator at maxUrls skips its final cache write.
        if !from_cache && consumed_all {
            cache.set(
                "cc_urls",
                &key,
                json!(candidates.join("\n")),
                7.0 * 24.0 * 3600.0 * 1000.0,
            );
        }
    }
    stats.total_discovered = urls.len();
    let urls = urls
        .into_iter()
        .filter_map(|u| canonical(&u, &cache))
        .filter(|url| {
            opts.network_policy
                .is_none_or(|policy| policy.check_url(url).is_ok())
        })
        .filter(|u| !opts.filter_nonsense_urls || !nonsense(u))
        .filter(|u| patterns.is_empty() || patterns.iter().any(|rx| rx.is_match(u)))
        .filter(|u| in_scope(u, domain, &path))
        .filter(|u| matches_url_path_filters(u, &opts.include_paths, &opts.exclude_paths))
        .take(opts.max_urls.unwrap_or(usize::MAX))
        .collect::<Vec<_>>();
    let mut seeds = if let Some(checker) = checker.as_mut() {
        checker(urls.clone(), opts)?
    } else {
        vec![]
    };
    if checker.is_none() {
        for url in urls {
            let mut status = "unknown";
            if opts.respect_robots && !robots_allowed(&url, &opts.user_agent) {
                status = "not_valid";
            } else {
                if opts.respect_robots
                    && (opts.live_check || opts.extract_head)
                    && let Ok(response) = fetch(&url, &head)
                    && response.headers.get("x-robots-tag").is_some_and(|s| {
                        let s = s.to_ascii_lowercase();
                        s.contains("noindex") || s.contains("nofollow")
                    })
                {
                    status = "not_valid";
                }
                if opts.live_check && status != "not_valid" {
                    let key = format!("live_{url}");
                    if let Some(cached) = cache.get("live", &key).filter(|v| v["status"] == "valid")
                    {
                        seeds.push(cached);
                        continue;
                    }
                    status = if fetch(
                        &url,
                        &FetchTextOptions {
                            timeout_ms: timeout,
                            ..head.clone()
                        },
                    )
                    .is_ok_and(|r| (200..300).contains(&r.status))
                    {
                        "valid"
                    } else {
                        "not_valid"
                    };
                    cache.set(
                        "live",
                        &key,
                        json!({"url":url,"status":status}),
                        12.0 * 3600.0 * 1000.0,
                    );
                }
            }
            seeds.push(json!({"url":url,"status":status}));
        }
    }
    // Extraction/ranking is a distinct pass so it can be tested against the source.
    if opts.extract_head && !opts.query.is_empty() {
        let mut prefetched = if let Some(cancelled) = cancelled {
            let jobs = seeds
                .iter()
                .filter(|seed| seed["status"] != "not_valid")
                .filter_map(|seed| seed["url"].as_str())
                .map(|url| {
                    (
                        url.to_owned(),
                        FetchTextOptions {
                            head_only: true,
                            follow_redirects: false,
                            headers: std::collections::BTreeMap::from([(
                                "Accept-Encoding".into(),
                                "identity".into(),
                            )]),
                            ..get.clone()
                        },
                    )
                })
                .collect::<Vec<_>>();
            let urls = jobs.iter().map(|(url, _)| url.clone()).collect::<Vec<_>>();
            urls.into_iter()
                .zip(crate::discovery_parallel::fetch_heads(
                    jobs,
                    opts.concurrency,
                    cancelled,
                ))
                .collect::<std::collections::HashMap<_, _>>()
        } else {
            Default::default()
        };
        let mut with_text = vec![];
        let mut without_text = vec![];
        let mut documents = vec![];
        static ROBOTS_META: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(
                r#"(?i)<meta[^>]+name=["']robots["'][^>]*content=["']([^"']+)["'][^>]*>"#,
            )
            .unwrap()
        });
        for mut seed in seeds {
            if seed["status"] != "not_valid" {
                let requested = seed["url"].as_str().unwrap().to_owned();
                let mut current = requested.clone();
                let mut result = None;
                for redirect in 0..=5 {
                    let request = FetchTextOptions {
                        head_only: true,
                        follow_redirects: false,
                        headers: std::collections::BTreeMap::from([(
                            "Accept-Encoding".into(),
                            "identity".into(),
                        )]),
                        ..get.clone()
                    };
                    let prefetched_response = prefetched.remove(&current);
                    let followed = prefetched_response.is_some();
                    let Ok(response) =
                        prefetched_response.unwrap_or_else(|| fetch(&current, &request))
                    else {
                        break;
                    };
                    if followed {
                        // Native workers already consumed the redirect allowance.
                        if (300..400).contains(&response.status) {
                            break;
                        }
                        if let Some(final_url) = &response.final_url {
                            current = final_url.clone();
                        }
                    }
                    if (300..400).contains(&response.status) {
                        if redirect < 5
                            && let Some(next) = response
                                .headers
                                .get("location")
                                .and_then(|s| Url::parse(&current).ok()?.join(s).ok())
                        {
                            current = next.to_string();
                            continue;
                        }
                        break;
                    }
                    if (200..300).contains(&response.status) {
                        let html = response.content;
                        if !html.to_ascii_lowercase().contains("</head>") {
                            if ROBOTS_META.captures(&html).is_some_and(|m| {
                                let v = m[1].to_ascii_lowercase();
                                v.contains("noindex") || v.contains("nofollow")
                            }) {
                                break;
                            }
                            cache.set(
                                "head_html",
                                &requested,
                                json!({"head":html,"finalUrl":current}),
                                24.0 * 3600.0 * 1000.0,
                            );
                        }
                        result = Some(html);
                    }
                    break;
                }
                if let Some(html) = result {
                    seed["url"] = current.into();
                    seed["headData"] = head_data(&html);
                }
                let text = head_text(&seed["headData"]);
                if !text.trim().is_empty() {
                    documents.push(text);
                    with_text.push(seed);
                    continue;
                }
                seed["relevanceScore"] =
                    json!(url_score(&opts.query, seed["url"].as_str().unwrap()));
            }
            without_text.push(seed);
        }
        for (seed, score) in with_text.iter_mut().zip(bm25(&opts.query, &documents)) {
            seed["relevanceScore"] = json!(score);
        }
        with_text.extend(without_text);
        seeds = with_text;
        if let Some(threshold) = opts.score_threshold {
            seeds.retain(|seed| {
                seed["status"] == "not_valid"
                    || seed["relevanceScore"]
                        .as_f64()
                        .is_some_and(|score| score >= threshold)
            });
        }
        seeds.sort_by(
            |a, b| match (a["status"] == "not_valid", b["status"] == "not_valid") {
                (true, false) => std::cmp::Ordering::Greater,
                (false, true) => std::cmp::Ordering::Less,
                _ => b["relevanceScore"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .partial_cmp(&a["relevanceScore"].as_f64().unwrap_or(0.0))
                    .unwrap_or(std::cmp::Ordering::Equal),
            },
        );
    }
    Ok(Output { seeds, stats })
}

pub fn seed_domain(input: &str, opts: &Options, cancelled: &AtomicBool) -> Result<Output> {
    let mut checker =
        |urls: Vec<String>, opts: &Options| crate::seed_checks::run(urls, opts, cancelled);
    discover_inner(
        input,
        opts,
        |url, options| crate::http::fetch_text_content(url, options, cancelled),
        |url, ua| {
            !opts.respect_robots
                || crate::robots::check_with(url, ua, |target, request| {
                    let mut request = request.clone();
                    request.network_policy = opts.network_policy;
                    crate::http::fetch_text_content(target, &request, cancelled)
                })
                .0
        },
        Some(&mut checker),
        Some(cancelled),
    )
}

fn head_data(html: &str) -> Value {
    static REL_SEPARATOR: LazyLock<regex::Regex> =
        LazyLock::new(|| regex::Regex::new(r"\s+").unwrap());
    let root = crate::content::parser::parse(html);
    let mut nodes = vec![];
    root.elements(&mut nodes);
    let mut data = json!({"meta":{},"link":{},"jsonld":[]});
    if let Some(title) = nodes
        .iter()
        .find(|n| n.name == "title")
        .map(|n| n.text().trim().to_owned())
        .filter(|s| !s.is_empty())
    {
        data["title"] = title.into();
    }
    if let Some(lang) = nodes
        .iter()
        .find(|n| n.name == "html")
        .and_then(|n| n.attr("lang"))
        .filter(|s| !s.is_empty())
    {
        data["lang"] = lang.into();
    }
    if let Some(charset) = nodes
        .iter()
        .filter(|n| n.name == "meta")
        .find_map(|n| n.attr("charset"))
        .filter(|s| !s.is_empty())
    {
        data["charset"] = charset.to_lowercase().into();
    } else if let Some(content) = nodes
        .iter()
        .filter(|n| n.name == "meta" && n.attr("http-equiv") == Some("content-type"))
        .find_map(|n| n.attr("content"))
        && let Some(cap) = regex::Regex::new("(?i)charset=([^;]+)")
            .unwrap()
            .captures(content)
    {
        data["charset"] = cap[1].to_lowercase().into();
    }
    for node in nodes {
        if node.name == "meta"
            && let (Some(key), Some(value)) = (
                node.attr("name")
                    .filter(|s| !s.is_empty())
                    .or_else(|| node.attr("property").filter(|s| !s.is_empty()))
                    .or_else(|| node.attr("http-equiv")),
                node.attr("content").filter(|s| !s.is_empty()),
            )
        {
            data["meta"][key.to_lowercase()] = value.into();
        }
        if node.name == "link"
            && let Some(rel) = node.attr("rel").filter(|s| !s.is_empty())
        {
            let mut entry = json!({});
            for key in ["href", "as", "type", "hreflang"] {
                if let Some(value) = node.attr(key) {
                    entry[key] = value.into();
                }
            }
            for rel in REL_SEPARATOR.split(&rel.to_lowercase()) {
                if data["link"].get(rel).is_none() {
                    data["link"][rel] = json!([]);
                }
                data["link"][rel]
                    .as_array_mut()
                    .unwrap()
                    .push(entry.clone());
            }
        }
        if node.name == "script"
            && node.attr("type") == Some("application/ld+json")
            && let Ok(value) = serde_json::from_str::<Value>(&node.text())
        {
            data["jsonld"].as_array_mut().unwrap().push(value);
        }
    }
    data
}
fn head_text(head: &Value) -> String {
    let mut values = vec![];
    if let Some(title) = head["title"].as_str() {
        values.push(title.to_owned());
    }
    for key in [
        "description",
        "keywords",
        "author",
        "subject",
        "summary",
        "abstract",
        "og:title",
        "og:description",
        "og:site_name",
        "article:tag",
        "twitter:title",
        "twitter:description",
        "twitter:image:alt",
        "dc.title",
        "dc.description",
        "dc.subject",
        "dc.creator",
    ] {
        if let Some(value) = head["meta"][key].as_str().filter(|s| !s.is_empty()) {
            values.push(value.into());
        }
    }
    for row in head["jsonld"].as_array().into_iter().flatten() {
        for key in ["name", "headline", "description", "abstract", "keywords"] {
            if let Some(s) = row[key].as_str() {
                values.push(s.into());
            } else if let Some(array) = row[key].as_array() {
                values.extend(array.iter().filter_map(Value::as_str).map(str::to_owned));
            }
        }
        for item in row["@graph"].as_array().into_iter().flatten() {
            for key in ["name", "headline", "description"] {
                if let Some(s) = item[key].as_str() {
                    values.push(s.into());
                }
            }
        }
    }
    values
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}
fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || crate::content::space(c) {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split(crate::content::space)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
fn bm25(query: &str, documents: &[String]) -> Vec<f64> {
    if query.is_empty() || documents.is_empty() {
        return vec![0.0; documents.len()];
    }
    let docs = documents.iter().map(|s| tokens(s)).collect::<Vec<_>>();
    if docs.iter().all(Vec::is_empty) {
        return vec![0.0; documents.len()];
    }
    let n = docs.len() as f64;
    let average = docs.iter().map(|d| d.len().max(1) as f64).sum::<f64>() / n;
    let mut seen = HashSet::new();
    let query = tokens(query)
        .into_iter()
        .filter(|term| seen.insert(term.clone()))
        .collect::<Vec<_>>();
    let mut scores = vec![];
    for doc in &docs {
        let mut score = 0.0;
        for term in &query {
            let tf = doc.iter().filter(|s| *s == term).count() as f64;
            if tf == 0.0 {
                continue;
            }
            let df = docs.iter().filter(|d| d.contains(term)).count() as f64;
            let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
            score +=
                idf * (tf * 2.5) / (tf + 1.5 * (0.25 + 0.75 * doc.len().max(1) as f64 / average));
        }
        scores.push(score);
    }
    let min = scores.iter().copied().fold(f64::INFINITY, f64::min);
    let max = scores.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if max == min {
        vec![0.5; scores.len()]
    } else {
        scores
            .into_iter()
            .map(|s| (s - min) / (max - min))
            .collect()
    }
}
fn url_score(query: &str, input: &str) -> f64 {
    let Ok(url) = Url::parse(input) else {
        return 0.0;
    };
    let query = query.to_lowercase();
    let mut parts = url
        .host_str()
        .unwrap_or("")
        .trim_start_matches("www.")
        .split('.')
        .map(str::to_owned)
        .collect::<Vec<_>>();
    parts.extend(
        url.path()
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
    );
    if let Some(params) = url.query() {
        for param in params.split('&') {
            if param.contains('=') {
                for part in param.split('=').take(2) {
                    let Some(decoded) = crate::urls::decode_component(part) else {
                        return 0.0;
                    };
                    parts.push(decoded.into_owned());
                }
            }
        }
    }
    let mut scores = vec![];
    let length = |s: &str| s.encode_utf16().count() as f64;
    for part in &parts {
        let part = part.to_lowercase();
        if query.contains(&part) && length(&part) > 2.0 {
            scores.push(1.0);
        } else if part.contains(&query) {
            scores.push(0.9);
        }
    }
    for token in query.split(crate::content::space).filter(|s| !s.is_empty()) {
        let mut found: Option<f64> = None;
        for part in &parts {
            let part = part.to_lowercase();
            let value = if part.contains(token) {
                Some(0.7 * length(token) / length(&part))
            } else if token.contains(&part) && length(&part) > 2.0 {
                Some(0.6 * length(&part) / length(token))
            } else {
                None
            };
            if let Some(value) = value {
                found = Some(found.unwrap_or(0.0).max(value));
            }
        }
        if let Some(value) = found {
            scores.push(value);
        }
    }
    let ngrams = |s: &str| {
        let chars = s.encode_utf16().collect::<Vec<_>>();
        chars.windows(3).map(|w| w.to_vec()).collect::<HashSet<_>>()
    };
    let text = parts.join(" ").to_lowercase();
    if length(&query) >= 3.0 && length(&text) >= 3.0 {
        let q = ngrams(&query);
        let u = ngrams(&text);
        scores.push(0.5 * q.intersection(&u).count() as f64 / q.union(&u).count() as f64);
    }
    if scores.is_empty() {
        return 0.0;
    }
    scores.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    let mut sum = 0.0;
    let mut weights = 0.0;
    for (i, score) in scores.into_iter().enumerate() {
        let w = 1.0 / (i + 1) as f64;
        sum += score * w;
        weights += w;
    }
    (sum / weights).min(1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_paths_are_valid_seeds() {
        for path in ["/a", "/7", "/ai", "/go", "/uk", "/v1", "/x/y", "/q?id=2"] {
            assert!(!nonsense(&format!("https://example.org{path}")), "{path}");
        }
    }

    #[test]
    fn public_policy_covers_probes_sitemaps_and_result_checks() {
        use crate::network::Policy;
        let opts = Options {
            network_policy: Some(Policy::Public),
            live_check: true,
            extract_head: true,
            filter_nonsense_urls: false,
            ..Default::default()
        };
        let mut visited = HashSet::new();
        let results = discover("https://example.org", &opts, |url, request| {
            assert_eq!(request.network_policy, Some(Policy::Public));
            visited.insert(url.to_owned());
            let content = match url {
                "https://example.org/robots.txt" => "Sitemap: https://example.org/index.xml",
                "https://example.org/index.xml" => "<sitemapindex><sitemap><loc>https://example.org/part.xml</loc></sitemap></sitemapindex>",
                "https://example.org/part.xml" => "<urlset><url><loc>https://example.org/article</loc></url><url><loc>http://127.0.0.1/private</loc></url></urlset>",
                "https://example.org/article" => "<title>Article</title>",
                _ => anyhow::bail!("missing fixture"),
            };
            Ok(FetchTextResult { content: content.to_owned(), content_type: None, headers: Default::default(), status: 200, final_url: None, response_time_ms: 0 })
        }, |_, _| true).unwrap();
        assert_eq!(results.seeds.len(), 1);
        assert!(visited.contains("https://example.org/article"));
        assert!(!visited.contains("http://127.0.0.1/private"));
    }

    #[test]
    fn reject_unsupported_sources_before_discovery() {
        let opts = Options {
            sources: vec!["sitemap".into(), "search".into()],
            ..Default::default()
        };
        let result = discover(
            "example.org",
            &opts,
            |_, _| panic!("should not fetch"),
            |_, _| panic!("should not check robots"),
        );
        assert!(result.is_err_and(|e| e.to_string().contains("Unknown seeding source")));
    }

    #[test]
    fn reference_pipeline() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/seed-pipeline-contract.json")).unwrap();
        for case in cases {
            let options: Options = serde_json::from_value(case["options"].clone()).unwrap();
            let result = discover(
                case["domain"].as_str().unwrap(),
                &options,
                |url, request| {
                    let (status, content) = if url == "https://example.com/robots.txt" {
                        (200, "Sitemap: https://example.com/sitemap.xml".to_owned())
                    } else if url == "https://example.com/sitemap.xml" {
                        (
                            200,
                            format!(
                                "<urlset>{}</urlset>",
                                case["urls"]
                                    .as_array()
                                    .unwrap()
                                    .iter()
                                    .map(|v| format!(
                                        "<url><loc>{}</loc></url>",
                                        v.as_str().unwrap()
                                    ))
                                    .collect::<String>()
                            ),
                        )
                    } else if let Some(html) = case["heads"][url].as_str() {
                        (200, html.to_owned())
                    } else {
                        (404, String::new())
                    };
                    Ok(FetchTextResult {
                        response_time_ms: 0,
                        status,
                        content: if request.method == Method::Head {
                            String::new()
                        } else {
                            content
                        },
                        headers: Default::default(),
                        content_type: None,
                        final_url: Some(url.into()),
                    })
                },
                |_, _| true,
            )
            .unwrap();
            let mut actual = serde_json::to_value(result).unwrap();
            for (a, b) in actual["seeds"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .zip(case["expected"]["seeds"].as_array().unwrap())
            {
                if let (Some(x), Some(y)) =
                    (a["relevanceScore"].as_f64(), b["relevanceScore"].as_f64())
                {
                    assert!((x - y).abs() < 1e-12);
                    a["relevanceScore"] = b["relevanceScore"].clone();
                }
            }
            assert_eq!(actual, case["expected"], "options: {}", case["options"]);
        }
    }
    #[test]
    fn reference_helpers() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/seed-contract.json")).unwrap();
        for case in cases {
            let actual = match case["kind"].as_str().unwrap() {
                "head" => {
                    let data = head_data(case["html"].as_str().unwrap());
                    assert_eq!(head_text(&data), case["text"].as_str().unwrap());
                    data
                }
                "bm25" => json!(bm25(
                    case["query"].as_str().unwrap(),
                    &serde_json::from_value::<Vec<String>>(case["documents"].clone()).unwrap()
                )),
                "url" => json!(url_score(
                    case["query"].as_str().unwrap(),
                    case["url"].as_str().unwrap()
                )),
                "nonsense" => json!(nonsense(case["url"].as_str().unwrap())),
                _ => unreachable!(),
            };
            if let (Some(a), Some(b)) = (actual.as_f64(), case["expected"].as_f64()) {
                assert!((a - b).abs() < 1e-12, "{case}: {actual}");
            } else if case["kind"] == "bm25" {
                for (a, b) in actual
                    .as_array()
                    .unwrap()
                    .iter()
                    .zip(case["expected"].as_array().unwrap())
                {
                    assert!(
                        (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() < 1e-12,
                        "{case}: {actual}"
                    );
                }
            } else {
                assert_eq!(actual, case["expected"], "{case}");
            }
        }
    }
}

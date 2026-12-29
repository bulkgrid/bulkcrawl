use std::cmp::Ordering;
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrdering};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::public_http::{PublicHttp, public_url};
use crate::urls::decode_component;

const MAX_SITEMAPS: usize = 100;
const MAX_CANDIDATES: usize = 100_000;
const BUDGET_WARNING: &str = "Sitemap discovery stopped at its document or URL budget.";

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct MapOptions {
    /// Mapping remains public-only, including when local crawling is enabled.
    pub network_policy: Option<crate::network::Policy>,
    pub search: Option<String>,
    pub include_subdomains: bool,
    pub ignore_query_parameters: bool,
    pub limit: usize,
    pub timeout: u64,
}

impl Default for MapOptions {
    fn default() -> Self {
        Self {
            network_policy: None,
            search: None,
            include_subdomains: true,
            ignore_query_parameters: true,
            limit: 5000,
            timeout: 60_000,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct MapLink {
    pub url: String,
}

#[derive(Debug, Serialize)]
pub struct MapResult {
    pub success: bool,
    pub links: Vec<MapLink>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

fn normalized_link(value: &str, root: &Url, options: &MapOptions) -> Option<String> {
    let mut url = public_url(value)?;
    let strip_www = |host: &str| host.strip_prefix("www.").unwrap_or(host).to_owned();
    let host = strip_www(url.host_str()?);
    let root_host = strip_www(root.host_str()?);
    if host != root_host
        && !(options.include_subdomains
            && host
                .strip_suffix(&root_host)
                .is_some_and(|s| s.ends_with('.')))
    {
        return None;
    }
    url.set_fragment(None);
    if options.ignore_query_parameters {
        url.set_query(None);
    }
    Some(url.into())
}

fn robots_sitemaps(text: &str) -> impl Iterator<Item = Url> + '_ {
    text.lines().filter_map(|line| {
        let (key, value) = line.split('#').next()?.split_once(':')?;
        let value = value.trim();
        if key.trim().eq_ignore_ascii_case("sitemap") && !value.contains(char::is_whitespace) {
            public_url(value)
        } else {
            None
        }
    })
}

pub fn map(
    url: &str,
    opts: &MapOptions,
    cancelled: &AtomicBool,
    compare: impl Fn(&str, &str) -> Ordering,
) -> Result<MapResult> {
    let http = PublicHttp::new();
    discover(
        url,
        opts,
        cancelled,
        |url, deadline| http.read(url, deadline),
        compare,
    )
}

fn discover(
    root: &str,
    options: &MapOptions,
    cancelled: &AtomicBool,
    mut fetch: impl FnMut(&Url, Instant) -> Option<String>,
    compare: impl Fn(&str, &str) -> Ordering,
) -> Result<MapResult> {
    crate::network::Policy::Public.check_url(root)?;
    let root = public_url(root)
        .ok_or_else(|| anyhow::anyhow!("Expected an HTTP(S) URL without credentials"))?;
    ensure!(
        (1..=MAX_CANDIDATES).contains(&options.limit),
        "Invalid map limit"
    );
    ensure!(
        (1000..=150_000).contains(&options.timeout),
        "Invalid map timeout"
    );
    let search = options.search.as_deref().map(str::trim);
    ensure!(
        search.is_none_or(|s| !s.is_empty() && s.encode_utf16().count() <= 500),
        "Invalid map search"
    );
    let terms: Vec<_> = search
        .unwrap_or("")
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let limit = if search.is_some() {
        MAX_CANDIDATES
    } else {
        options.limit
    };
    let deadline = Instant::now() + Duration::from_millis(options.timeout);
    let check = || -> Result<()> {
        ensure!(!cancelled.load(AtomicOrdering::Relaxed), "Map cancelled");
        ensure!(Instant::now() < deadline, "Map timed out");
        Ok(())
    };
    check()?;
    let mut queue = VecDeque::from([root.join("/sitemap.xml")?, root.join("/sitemap_index.xml")?]);
    let mut seen: HashSet<_> = queue.iter().cloned().collect();
    let mut exhausted = false;
    let robots = fetch(&root.join("/robots.txt")?, deadline).unwrap_or_default();
    for url in robots_sitemaps(&robots) {
        if seen.len() >= MAX_SITEMAPS {
            exhausted = true;
            break;
        }
        if seen.insert(url.clone()) {
            queue.push_back(url);
        }
    }

    let mut links = HashSet::new();
    let mut readable = 0;
    while let Some(url) = queue.pop_front() {
        check()?;
        if links.len() >= limit {
            exhausted = true;
            break;
        }
        let Some(xml) = fetch(&url, deadline) else {
            continue;
        };
        let Some(document) = crate::sitemap::parse(&xml) else {
            continue;
        };
        readable += 1;
        for value in document.urls {
            if let Some(link) = normalized_link(&value, &root, options) {
                links.insert(link);
            }
            if links.len() >= limit {
                break;
            }
        }
        for value in document.nested {
            if let Some(nested) = public_url(&value)
                && !seen.contains(&nested)
            {
                if seen.len() < MAX_SITEMAPS {
                    seen.insert(nested.clone());
                    queue.push_back(nested);
                } else {
                    exhausted = true;
                }
            }
        }
    }
    check()?;
    let mut ranked = Vec::new();
    for url in links {
        let score = if terms.is_empty() {
            0
        } else {
            let text = decode_component(&url)
                .unwrap_or_else(|| url.as_str().into())
                .to_lowercase();
            terms
                .iter()
                .filter(|term| text.contains(term.as_str()))
                .count()
        };
        if terms.is_empty() || score > 0 {
            ranked.push((score, url));
        }
    }
    ranked.sort_unstable_by(|(a_score, a), (b_score, b)| {
        b_score.cmp(a_score).then_with(|| compare(a, b))
    });
    let mut warnings = Vec::new();
    if exhausted {
        warnings.push(BUDGET_WARNING.into());
    }
    if readable == 0 {
        warnings.push("No readable sitemap was found.".into());
    }
    check()?;
    Ok(MapResult {
        success: true,
        links: ranked
            .into_iter()
            .take(options.limit)
            .map(|(_, url)| MapLink { url })
            .collect(),
        warnings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn map_rejects_restricted_roots_and_nested_documents_before_fetching() {
        let options: MapOptions = serde_json::from_str(r#"{"networkPolicy":"public"}"#).unwrap();
        let cancel = AtomicBool::new(false);
        assert!(
            discover(
                "http://127.0.0.1/",
                &options,
                &cancel,
                |_, _| panic!("private root"),
                str::cmp
            )
            .is_err()
        );
        let result = discover("https://example.org", &options, &cancel, |url, _| {
            assert_eq!(url.host_str(), Some("example.org"));
            match url.path() {
                "/robots.txt" => Some("Sitemap: http://127.0.0.1/robots.xml".into()),
                "/sitemap.xml" => Some("<sitemapindex><sitemap><loc>http://[::1]/private.xml</loc></sitemap></sitemapindex>".into()),
                _ => None,
            }
        }, str::cmp).unwrap();
        assert!(result.links.is_empty());
    }

    #[test]
    fn traverses_each_sitemap_once_and_returns_ranked_urls() {
        let docs = HashMap::from([
            (
                "/robots.txt",
                "Sitemap: https://example.org/custom.xml # index",
            ),
            (
                "/custom.xml",
                "<sitemapindex><sitemap><loc>https://example.org/part</loc></sitemap></sitemapindex>",
            ),
            (
                "/part",
                r#"<x:urlset xmlns:x="urn:s" xmlns:i="urn:image">
                <x:sitemap><x:loc>https://example.org/custom.xml</x:loc></x:sitemap>
                <x:url><x:loc>https://example.org/%70ython-sdk?x=1&amp;y=2</x:loc>
                <i:image><i:loc>https://example.org/photo</i:loc></i:image></x:url>
                <x:url><x:loc>https://other.example/python-sdk</x:loc></x:url>
                <x:url><x:loc>https://DOCS.example.org/python#here</x:loc></x:url>
                <x:url><x:loc>https://docs.example.org/python?foo=1</x:loc></x:url>
                </x:urlset>"#,
            ),
        ]);
        let mut visited = Vec::new();
        let result = discover(
            "https://example.org/docs/",
            &MapOptions {
                search: Some("Python SDK".into()),
                ..Default::default()
            },
            &AtomicBool::new(false),
            |url, _| {
                assert!(!visited.contains(&url.path().to_owned()));
                visited.push(url.path().to_owned());
                docs.get(url.path()).map(|s| s.to_string())
            },
            str::cmp,
        )
        .unwrap();
        assert_eq!(
            result.links.iter().map(|l| &*l.url).collect::<Vec<_>>(),
            [
                "https://example.org/%70ython-sdk",
                "https://docs.example.org/python"
            ]
        );
        assert!(result.warnings.is_empty());
        assert_eq!(
            visited,
            [
                "/robots.txt",
                "/sitemap.xml",
                "/sitemap_index.xml",
                "/custom.xml",
                "/part"
            ]
        );
    }

    #[test]
    fn rejects_invalid_and_cancelled_maps_before_io() {
        for (root, opts, cancelled) in [
            ("file:///x", MapOptions::default(), false),
            (
                "https://example.org",
                MapOptions {
                    limit: 0,
                    ..Default::default()
                },
                false,
            ),
            (
                "https://example.org",
                MapOptions {
                    timeout: 999,
                    ..Default::default()
                },
                false,
            ),
            (
                "https://example.org",
                MapOptions {
                    search: Some(" ".into()),
                    ..Default::default()
                },
                false,
            ),
            ("https://example.org", MapOptions::default(), true),
        ] {
            assert!(
                discover(
                    root,
                    &opts,
                    &AtomicBool::new(cancelled),
                    |_, _| panic!("unexpected fetch"),
                    str::cmp
                )
                .is_err()
            );
        }
    }

    #[test]
    fn warns_on_missing_sitemaps_and_does_not_fetch_pages() {
        let result = discover(
            "https://example.org",
            &MapOptions::default(),
            &AtomicBool::new(false),
            |_, _| Some("<html/>".into()),
            str::cmp,
        )
        .unwrap();
        assert_eq!(result.warnings, ["No readable sitemap was found."]);
        assert!(result.links.is_empty());
    }
}

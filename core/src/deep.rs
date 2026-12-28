//! Browser-independent breadth-first traversal state, matching DeepCrawlService.
use crate::urls::{NormalizeOptions, matches_paths, normalize_parsed, normalize_url};
use indexmap::{IndexMap, IndexSet};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use url::{Position, Url};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeepOptions {
    pub max_depth: u32,
    #[serde(default)]
    pub seed_options: Option<Value>,
    #[serde(default)]
    pub max_pages: Option<usize>,
    #[serde(default)]
    pub include_external: bool,
    #[serde(default)]
    pub include_document_links: bool,
    #[serde(default)]
    pub restrict_to_start_path: bool,
    #[serde(default)]
    pub include_paths: Vec<String>,
    #[serde(default)]
    pub exclude_paths: Vec<String>,
    #[serde(default)]
    pub score_threshold: f64,
    #[serde(default)]
    pub normalize_scores: Option<bool>,
    #[serde(default = "empty_object")]
    pub crawl_options: Value,
}
fn empty_object() -> Value {
    json!({})
}
fn normalize(input: &str, base: Option<&str>) -> Option<String> {
    normalize_url(
        input,
        &NormalizeOptions {
            base: base.map(str::to_owned),
            ..Default::default()
        },
    )
}
fn host(url: &Url) -> &str {
    &url[Position::BeforeHost..Position::AfterPort]
}
fn variants(host: String) -> [String; 2] {
    let other = host
        .strip_prefix("www.")
        .map(str::to_owned)
        .unwrap_or_else(|| format!("www.{host}"));
    [host, other]
}
fn scope(path: &str) -> &str {
    let p = path.trim_end_matches('/');
    if p.is_empty() { "/" } else { p }
}

type Level = IndexMap<Arc<str>, (Option<Arc<str>>, u32)>;

pub struct Frontier {
    options: DeepOptions,
    scopes: HashMap<String, String>,
    visited: HashSet<Arc<str>>,
    skipped: HashSet<String>,
    // Keep breadth-first order, but look up parent/depth by URL when
    // concurrent requests complete out of order on wide levels.
    current: Level,
    next: Level,
    pub pages_crawled: usize,
}
impl Frontier {
    pub fn new(root: &str, seeds: &[String], options: DeepOptions) -> Self {
        let starts: IndexSet<_> = seeds
            .iter()
            .filter_map(|s| normalize(s, None))
            .chain(normalize(root, Some(root)))
            .collect();
        let mut state = Self {
            options,
            scopes: HashMap::new(),
            visited: HashSet::new(),
            skipped: HashSet::new(),
            current: IndexMap::new(),
            next: IndexMap::new(),
            pages_crawled: 0,
        };
        if state.options.restrict_to_start_path {
            let roots = normalize(root, Some(root))
                .map(|s| vec![s])
                .unwrap_or_else(|| starts.iter().cloned().collect());
            for value in roots {
                if let Ok(url) = Url::parse(&value) {
                    let path = scope(url.path());
                    if path != "/" {
                        for h in variants(host(&url).into()) {
                            let entry = state.scopes.entry(h).or_default();
                            if path.len() > entry.len() {
                                *entry = path.into();
                            }
                        }
                    }
                }
            }
        }
        for value in starts {
            if state.can_process(&value) {
                let value: Arc<str> = value.into();
                state.visited.insert(value.clone());
                state.current.insert(value, (None, 0));
            } else {
                state.skipped.insert(value);
            }
        }
        state
    }
    pub fn done(&self) -> bool {
        self.pages_crawled >= self.options.max_pages.unwrap_or(usize::MAX)
    }
    pub fn urls(&self) -> Vec<String> {
        if self.done() {
            vec![]
        } else {
            self.current.keys().map(|u| u.to_string()).collect()
        }
    }
    pub fn advance(&mut self) {
        self.current = std::mem::take(&mut self.next);
    }
    pub fn skipped_count(&self) -> usize {
        // The reference returns before publishing stats when no seed survives.
        if self.visited.is_empty() {
            0
        } else {
            self.skipped.len()
        }
    }
    pub fn crawl_options(&self) -> Value {
        let mut options = self.options.crawl_options.clone();
        let mut formats = options
            .get("formats")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        // An explicit links-only crawl needs the original DOM but no reading copy.
        if formats.as_slice() == ["links"] {
            return options;
        }
        for value in ["links", "cleanHtml", "markdown"] {
            let value = json!(value);
            if !formats.contains(&value) {
                formats.push(value);
            }
        }
        options["formats"] = formats.into();
        options
    }
    fn can_process(&self, input: &str) -> bool {
        Url::parse(input).is_ok_and(|url| self.allowed(&url))
    }

    fn allowed(&self, url: &Url) -> bool {
        if !matches_paths(
            url,
            &self.options.include_paths,
            &self.options.exclude_paths,
        ) {
            return false;
        }
        if !["http", "https"].contains(&url.scheme())
            || !url.host_str().is_some_and(|s| {
                s.contains('.') || self.options.crawl_options["networkPolicy"] == "local"
            })
        {
            return false;
        }
        if let Some(start) = self.scopes.get(host(url)) {
            let path = scope(url.path());
            if path != start && !path.starts_with(&format!("{start}/")) {
                return self.options.include_document_links
                    && crate::download::url_format(url.as_str()).is_some();
            }
        }
        true
    }
    /// Annotate a completed page and discover its children in completion order.
    pub fn handle(&mut self, result: &mut Value) {
        self.handle_scored(result, None);
    }

    pub fn score_candidates(&self, result: &Value) -> Vec<String> {
        let depth = result["url"]
            .as_str()
            .and_then(|url| self.current.get(url))
            .map(|entry| entry.1)
            .unwrap_or(0);
        if result["success"] != true
            || self.pages_crawled.saturating_add(1) >= self.options.max_pages.unwrap_or(usize::MAX)
            || depth >= self.options.max_depth
        {
            return vec![];
        }
        let mut seen = HashSet::new();
        self.json_links(result)
            .into_iter()
            .map(String::from)
            .filter(|url| {
                !self.visited.contains(url.as_str())
                    && !self.skipped.contains(url)
                    && self.can_process(url)
                    && seen.insert(url.clone())
            })
            .collect()
    }

    pub fn normalize_score(&self, values: &[f64]) -> f64 {
        let total: f64 = values.iter().sum();
        if self.options.normalize_scores.unwrap_or(true) && !values.is_empty() {
            total / values.len() as f64
        } else {
            total
        }
    }

    fn json_links(&self, result: &Value) -> Vec<Url> {
        self.child_links(
            result["url"].as_str().unwrap_or(""),
            result
                .pointer("/data/redirectedUrl")
                .and_then(Value::as_str),
            result
                .pointer("/data/links")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|link| link["href"].as_str()),
        )
    }

    fn child_links<'a>(
        &self,
        source: &str,
        redirect: Option<&str>,
        links: impl Iterator<Item = &'a str>,
    ) -> Vec<Url> {
        let Ok(src) = Url::parse(source) else {
            return vec![];
        };
        let redirected = redirect
            .filter(|&s| s != source)
            .and_then(|s| Url::parse(s).ok());
        let mut origin = None;
        let mut internal = Vec::new();
        let mut external = Vec::new();
        for href in links {
            // Resolved, previously admitted URLs need no further processing.
            // A trailing slash can still change under a second normalization.
            if !href.ends_with('/') && self.visited.contains(href) {
                continue;
            }
            let parsed = if href.starts_with("https://") || href.starts_with("http://") {
                Url::parse(href).ok()
            } else {
                origin
                    .get_or_insert_with(|| {
                        Url::parse(&format!("{}/", src.origin().ascii_serialization())).ok()
                    })
                    .as_ref()
                    .and_then(|base| base.join(href).ok())
            };
            let Some(url) = parsed else { continue };
            let same = |other: &Url| {
                let (anchor, page) = (host(&url), host(other));
                anchor == page
                    || match page.strip_prefix("www.") {
                        Some(bare) => bare == anchor,
                        None => anchor.strip_prefix("www.") == Some(page),
                    }
            };
            if same(&src) || redirected.as_ref().is_some_and(same) {
                internal.push(normalize_parsed(url, &NormalizeOptions::default()));
            } else if self.options.include_external {
                external.push(normalize_parsed(url, &NormalizeOptions::default()));
            }
        }
        internal.extend(external);
        internal
    }

    fn observe(
        &mut self,
        source: &str,
        success: bool,
        metadata: Option<&mut Value>,
    ) -> Option<u32> {
        let (parent, depth) = self.current.get(source).cloned().unwrap_or_default();
        if let Some(meta) = metadata.and_then(Value::as_object_mut) {
            meta.insert("depth".into(), depth.into());
            meta.insert("parentUrl".into(), parent.as_deref().into());
        }
        if !success {
            return None;
        }
        self.pages_crawled += 1;
        (!self.done() && depth < self.options.max_depth).then_some(depth)
    }

    /// Consume native links and update metadata in place, without a JSON round trip.
    pub fn handle_page(&mut self, result: &mut crate::contract::CrawlResult) {
        let Some(depth) = self.observe(
            &result.url,
            result.success,
            result
                .data
                .as_mut()
                .and_then(|d| d.content.metadata.as_mut()),
        ) else {
            return;
        };
        let Some(data) = result.data.as_ref() else {
            return;
        };
        let Some(links) = data.content.links.as_ref().filter(|v| !v.is_empty()) else {
            return;
        };
        let children = self.child_links(
            &result.url,
            Some(&data.redirected_url),
            links.iter().map(|link| link.href.as_str()),
        );
        self.enqueue(&result.url, depth, children, None);
    }

    pub fn handle_scored(&mut self, result: &mut Value, scores: Option<&HashMap<String, f64>>) {
        let source = result["url"].as_str().unwrap_or("").to_owned();
        let Some(depth) = self.observe(
            &source,
            result["success"] == true,
            result.pointer_mut("/data/metadata"),
        ) else {
            return;
        };
        let links = self.json_links(result);
        if let Some(score) = self.enqueue(&source, depth, links, scores)
            && let Some(meta) = result
                .pointer_mut("/data/metadata")
                .and_then(Value::as_object_mut)
        {
            meta.insert("score".into(), json!(score));
        }
    }

    fn enqueue(
        &mut self,
        source: &str,
        depth: u32,
        internal: Vec<Url>,
        scores: Option<&HashMap<String, f64>>,
    ) -> Option<f64> {
        let mut valid = Vec::new();
        for mut url in internal {
            // The reference applies slash stripping at discovery and again at admission.
            if url.path().len() > 1 && url.path().ends_with('/') {
                url = normalize_parsed(url, &NormalizeOptions::default());
            }
            if self.visited.contains(url.as_str()) || self.skipped.contains(url.as_str()) {
                continue;
            }
            let score = scores
                .and_then(|scores| scores.get(url.as_str()))
                .copied()
                .unwrap_or(0.0);
            if !self.allowed(&url) || score < self.options.score_threshold {
                self.skipped.insert(url.into());
                continue;
            }
            let url: Arc<str> = url.as_str().into();
            self.visited.insert(url.clone());
            valid.push((url, score));
        }
        let remaining = self.options.max_pages.unwrap_or(usize::MAX) - self.pages_crawled;
        if valid.len() > remaining && scores.is_some() {
            valid.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        }
        if valid.is_empty() {
            return None;
        }
        let last_score = valid
            .iter()
            .take(remaining)
            .rev()
            .find(|(_, score)| *score != 0.0)
            .map(|p| p.1);
        let source = self
            .current
            .get_key_value(source)
            .map(|p| p.0.clone())
            .unwrap_or_else(|| source.into());
        self.next.extend(
            valid
                .into_iter()
                .take(remaining)
                .map(|(url, _)| (url, (Some(source.clone()), depth + 1))),
        );
        last_score
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn links_only_keeps_breadth_first_order_and_out_of_order_parents() {
        let options = serde_json::from_value(json!({
            "maxDepth": 3, "crawlOptions":{"formats":["links"],"httpOnly":true}
        }))
        .unwrap();
        let mut state = Frontier::new("https://example.org/", &[], options);
        assert_eq!(state.crawl_options()["formats"], json!(["links"]));
        let mut root = json!({"url":"https://example.org/","success":true,"data":{
            "metadata":{}, "links":[{"href":"/b"},{"href":"/a"},{"href":"/b"}]
        }});
        state.handle(&mut root);
        state.advance();
        assert_eq!(
            state.urls(),
            ["https://example.org/b", "https://example.org/a"]
        );
        for suffix in ["a", "b"] {
            let mut page = json!({"url":format!("https://example.org/{suffix}"),"success":true,
                "data":{"metadata":{},"links":[{"href":"/child"}]}});
            state.handle(&mut page);
            assert_eq!(page["data"]["metadata"]["depth"], 1);
        }
        state.advance();
        assert_eq!(state.urls(), ["https://example.org/child"]);
        let mut child =
            json!({"url":"https://example.org/child","success":true,"data":{"metadata":{}}});
        state.handle(&mut child);
        assert_eq!(
            child["data"]["metadata"],
            json!({"depth":2,"parentUrl":"https://example.org/a"})
        );
    }

    #[test]
    fn matches_reference_traversal_contracts() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/deep-contract.json")).unwrap();
        for mut case in cases {
            for result in case["expected"]["results"].as_array_mut().unwrap() {
                if let Some(score) = result
                    .pointer("/data/metadata/score")
                    .and_then(Value::as_f64)
                {
                    result["data"]["metadata"]["score"] = json!(score);
                }
            }
            let opts = serde_json::from_value(case["options"].clone()).unwrap();
            let seeds: Vec<String> = serde_json::from_value(case["seeds"].clone()).unwrap();
            let mut state = Frontier::new(case["root"].as_str().unwrap(), &seeds, opts);
            let mut batches = vec![];
            let mut results = vec![];
            while !state.urls().is_empty() {
                let urls = state.urls();
                batches.push(json!({"urls":urls,"options":state.crawl_options()}));
                let mut urls = urls;
                if case["reverse"] == true {
                    urls.reverse();
                }
                for url in urls {
                    let mut result = case["pages"][&url].clone();
                    let scores: Option<HashMap<String, f64>> =
                        serde_json::from_value(case["scores"].clone()).unwrap();
                    state.handle_scored(&mut result, scores.as_ref());
                    results.push(result);
                    if state.done() {
                        break;
                    }
                }
                state.advance();
            }
            assert_eq!(
                json!({"batches":batches,"results":results,"pagesCrawled":state.pages_crawled,"urlsSkipped":state.skipped_count()}),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }
}

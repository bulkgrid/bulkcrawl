//! Query-directed lexical crawl state; transport and callbacks stay in the runtime.
use crate::relevance::{Statistics, html_scores, tokenize};
use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Options {
    pub query: String,
    #[serde(default)]
    pub strategy: Option<String>,
    #[serde(default)]
    pub crawl: Value,
    #[serde(default)]
    pub filters: Value,
    #[serde(default)]
    pub semantic: Value,
    #[serde(default)]
    pub persistence: Value,
    #[serde(default)]
    pub embedding: Value,
    #[serde(default)]
    pub stream: bool,
}
#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Link {
    pub url: String,
    pub depth: usize,
    pub source_url: Option<String>,
    #[serde(default, flatten)]
    pub metadata: std::collections::BTreeMap<String, Value>,
}
pub struct State {
    pub semantic: crate::semantic::Semantic,
    pub options: Options,
    pub kb: Vec<Value>,
    pub stats: Statistics,
    pub pages: usize,
    pub depth: usize,
    pub confidence: f64,
    metric_components: (f64, f64, f64),
    metrics: Value,
    consistency_score: Value,
    history: Vec<f64>,
    crawled: HashSet<String>,
    crawled_order: Vec<String>,
    pending: Vec<Link>,
    signals: HashMap<String, (f64, f64)>,
    host: Option<String>,
    excluded: Vec<regress::Regex>,
}
fn link_value<'a>(link: &'a Link, key: &str) -> Option<&'a str> {
    link.metadata.get(key).and_then(Value::as_str)
}
fn num(v: &Value, key: &str, default: f64) -> f64 {
    v[key].as_f64().unwrap_or(default)
}
fn text(result: &Value) -> &str {
    result
        .pointer("/data/markdown/content")
        .or_else(|| result.pointer("/data/cleanHtml/content"))
        .and_then(Value::as_str)
        .unwrap_or("")
}
impl State {
    pub fn new(root: &str, options: Options) -> Result<Self> {
        ensure!(
            ["lexical", "embedding"].contains(&options.strategy.as_deref().unwrap_or("lexical")),
            "Unknown smart crawl strategy"
        );
        let excluded = options.filters["excludedPatterns"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|v| {
                regress::Regex::new(v.as_str().unwrap_or("")).map_err(|e| anyhow::anyhow!("{e}"))
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut state = Self {
            semantic: crate::semantic::Semantic::new(options.embedding.clone()),
            options,
            kb: vec![],
            stats: Default::default(),
            pages: 0,
            depth: 0,
            confidence: 0.0,
            metric_components: (0.0, 0.0, 0.0),
            metrics: json!({"confidence":0,"pagesCrawled":0,"depthReached":0,"newTermsHistory":[]}),
            consistency_score: json!(0),
            history: vec![],
            crawled: HashSet::new(),
            crawled_order: vec![],
            pending: vec![],
            signals: HashMap::new(),
            host: url::Url::parse(root).ok().and_then(|u| {
                u.host_str()
                    .map(|h| h.trim_start_matches("www.").to_owned())
            }),
            excluded,
        };
        if let Some(path) = state.options.persistence["resumeFrom"].as_str()
            && let Ok(bytes) = std::fs::read(path)
            && let Ok(saved) = serde_json::from_slice::<Value>(&bytes)
        {
            state.restore(&saved);
        }
        Ok(state)
    }
    pub fn needs_seed(&self, root: &str) -> bool {
        !self.crawled.contains(root)
    }
    fn restore(&mut self, saved: &Value) {
        // Match the reference when its optional repository is unavailable.
        // Resume is explicit traversal state, independent of response caching.
        self.crawled_order = serde_json::from_value(saved["crawled"].clone()).unwrap_or_default();
        self.crawled = self.crawled_order.iter().cloned().collect();
        if let Some(strategy) = saved["strategy"]
            .as_str()
            .filter(|s| ["lexical", "embedding"].contains(s))
        {
            self.options.strategy = Some(strategy.into());
        }
        self.pending = serde_json::from_value(saved["pending"].clone()).unwrap_or_default();
        self.pages = saved
            .pointer("/metrics/pagesCrawled")
            .and_then(Value::as_u64)
            .unwrap_or(0) as usize;
        self.confidence = saved
            .pointer("/metrics/confidence")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        self.stats.tf =
            serde_json::from_value(saved["termFrequencies"].clone()).unwrap_or_default();
        self.stats.df =
            serde_json::from_value(saved["documentFrequencies"].clone()).unwrap_or_default();
        self.stats.term_documents =
            serde_json::from_value(saved["documentsWithTerms"].clone()).unwrap_or_default();
        self.stats.documents = saved["totalDocuments"].as_u64().unwrap_or(0) as usize;
        self.stats.history = serde_json::from_value(
            saved
                .pointer("/metrics/newTermsHistory")
                .cloned()
                .unwrap_or(Value::Null),
        )
        .unwrap_or_default();
        if saved["metrics"].is_object() {
            self.metrics = saved["metrics"].clone();
        }
        self.semantic.coverage_shape = saved["coverageShape"].clone();
        self.semantic.gaps = saved.get("semanticGaps").cloned().unwrap_or(json!([]));
        self.consistency_score = saved.get("consistencyScore").cloned().unwrap_or(json!(0));
        self.metric_components = (
            num(&saved["metrics"], "coverage", 0.0),
            num(&saved["metrics"], "consistency", 0.0),
            num(&saved["metrics"], "saturation", 0.0),
        );
        self.semantic.train_queries =
            serde_json::from_value(saved["trainQueries"].clone()).unwrap_or_default();
        self.semantic.val_queries =
            serde_json::from_value(saved["valQueries"].clone()).unwrap_or_default();
        self.semantic.query =
            serde_json::from_value(saved["queryEmbedding"].clone()).unwrap_or_default();
        if self.options.persistence["initializeRepositoryService"] != false {
            let config = &self.options.crawl["crawlOptions"]["__repository"];
            if config["initialize"] != false {
                let base = config["baseDirectory"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| std::env::var("CRAWLER_BASE_DIRECTORY").ok())
                    .or_else(|| std::env::var("CRAWLER_CACHE_DIR").ok())
                    .unwrap_or_else(|| ".cache/crawler".into());
                self.kb.extend(crate::repository::hydrate(
                    std::path::Path::new(&base),
                    saved["kbUrls"].as_array().map(Vec::as_slice).unwrap_or(&[]),
                ));
            }
        }
        // The reference starts a fresh local depth/convergence loop on resume.
    }
    pub fn crawl_options(&self) -> Value {
        let mut options = self
            .options
            .crawl
            .get("crawlOptions")
            .filter(|v| v.is_object())
            .cloned()
            .unwrap_or_else(|| json!({}));
        let mut formats = options["formats"].as_array().cloned().unwrap_or_default();
        for format in ["links", "cleanHtml", "markdown"] {
            if !formats.contains(&json!(format)) {
                formats.push(json!(format));
            }
        }
        options["formats"] = json!(formats);
        options
    }
    fn allowed(&self, input: &str) -> bool {
        let Ok(url) = url::Url::parse(input) else {
            return false;
        };
        let host = url.host_str().unwrap_or("").to_lowercase();
        let host = host.trim_start_matches("www.");
        let domains = self.options.filters["allowedDomains"]
            .as_array()
            .filter(|v| !v.is_empty());
        let same = |domain: &str| {
            let domain = domain.to_lowercase();
            let domain = domain.trim_start_matches("www.");
            host == domain || host.ends_with(&format!(".{domain}"))
        };
        if let Some(domains) = domains {
            if !domains.iter().filter_map(Value::as_str).any(same) {
                return false;
            }
        } else if !self.options.filters["includeExternal"]
            .as_bool()
            .unwrap_or(false)
            && self.host.as_deref().is_some_and(|h| !same(h))
        {
            return false;
        }
        !self.excluded.iter().any(|rx| rx.find(input).is_some())
    }
    pub fn receive(&mut self, result: &mut Value, link: &Link) {
        if result
            .pointer("/data/metadata")
            .is_some_and(Value::is_object)
        {
            result["data"]["metadata"]["depth"] = json!(link.depth);
            result["data"]["metadata"]["parentUrl"] = json!(link.source_url);
        }
        let url = result["url"].as_str().unwrap_or("").to_owned();
        if self.crawled.insert(url.clone()) {
            self.crawled_order.push(url.clone());
            self.pages += 1;
        }
        let mut seen = HashSet::new();
        for item in result
            .pointer("/data/links")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let Some(href) = item.as_str().or_else(|| item["href"].as_str()) else {
                continue;
            };
            if let Some(next) = url::Url::parse(&url)
                .ok()
                .and_then(|u| u.join(href).ok())
                .map(|u| u.to_string())
                && seen.insert(next.clone())
                && !self.crawled.contains(&next)
                && self.allowed(&next)
            {
                self.pending.push(Link {
                    url: next,
                    depth: link.depth + 1,
                    source_url: Some(url.clone()),
                    metadata: ["text", "title", "headData"]
                        .into_iter()
                        .filter_map(|k| item.get(k).map(|v| (k.to_owned(), v.clone())))
                        .collect(),
                });
            }
        }
        self.stats.add(text(result));
        let query = tokenize(&self.options.query)
            .into_iter()
            .collect::<HashSet<_>>();
        let overlap = |tokens: Vec<String>| {
            if query.is_empty() {
                0.0
            } else {
                tokens.iter().filter(|s| query.contains(*s)).count() as f64 / query.len() as f64
            }
        };
        let title = overlap(tokenize(
            result
                .pointer("/data/metadata/title")
                .and_then(Value::as_str)
                .unwrap_or(""),
        ));
        let content = if let Some(html) = result
            .pointer("/data/cleanHtml/content")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
        {
            let (body, preview) = html_scores(html, &self.options.query);
            ((0.7 * body + 0.3 * preview) / 3.0).clamp(0.0, 1.0)
        } else {
            overlap(tokenize(text(result)).into_iter().take(200).collect())
        };
        self.signals.insert(url.clone(), (title, content));
        if self.is_embedding() {
            self.semantic.add(&url, text(result), &self.kb);
        }
        self.kb.push(result.clone());
    }
    fn is_embedding(&self) -> bool {
        self.options.strategy.as_deref() == Some("embedding")
    }
    pub fn page_limit(&self) -> bool {
        self.pages as f64 >= num(&self.options.crawl, "maxPages", 20.0)
    }
    pub fn next_batch(&mut self) -> Vec<Link> {
        if self.is_embedding() {
            self.semantic.prepare(&self.options.query);
        }
        if self.depth as f64 >= num(&self.options.crawl, "maxDepth", 5.0) || self.page_limit() {
            return vec![];
        }
        let saturation = self.stats.saturation();
        self.metric_components = (
            self.stats.coverage(&self.options.query),
            self.stats.consistency(),
            saturation,
        );
        let weight = |key, default| num(&self.options.semantic, key, default).clamp(0.0, 1.0);
        let base = if self.is_embedding() {
            self.semantic.coverage(&self.kb, false)
        } else {
            weight("coverageWeight", 0.4) * self.stats.coverage(&self.options.query)
                + weight("consistencyWeight", 0.3) * self.stats.consistency()
                + weight("saturationWeight", 0.3) * saturation
        };
        if self.is_embedding() {
            // The reference omits coverage until there are document embeddings.
            if !self.semantic.documents.is_empty() {
                self.metrics["coverage"] = json!(base);
            }
        } else {
            self.metrics["coverage"] = json!(self.metric_components.0);
            self.metrics["consistency"] = json!(self.metric_components.1);
            self.metrics["saturation"] = json!(self.metric_components.2);
        }
        if self.is_embedding()
            && self.pages > 0
            && base
                < self
                    .semantic
                    .number("minConfidenceThreshold", 0.1)
                    .clamp(0.0, 1.0)
        {
            self.metrics["stopReason"] = json!("below_minimum_relevance_threshold");
            self.metrics["isIrrelevant"] = json!(true);
            self.metrics["qualityConfidence"] = json!(base * 0.8);
            self.confidence = base;
            return vec![];
        }
        self.confidence = 0.5 * base + 0.5 * (1.0 - saturation);
        if self.confidence >= num(&self.options.crawl, "confidenceThreshold", 0.7)
            || (self.stats.history.len() >= 4 && saturation < 0.2)
        {
            return vec![];
        }
        self.history.push(self.confidence);
        if self.history.len() >= 2 {
            let improvement = self
                .history
                .windows(2)
                .map(|w| (w[1] - w[0]).abs())
                .sum::<f64>()
                / (self.history.len() - 1) as f64;
            if improvement < 0.1 * self.confidence {
                if !self.is_embedding() {
                    return vec![];
                }
                let validation = self.semantic.coverage(&self.kb, true);
                let valid = validation > self.semantic.number("validationMinScore", 0.3);
                self.metrics["validationScore"] = json!(validation);
                self.metrics["qualityConfidence"] = json!(if valid {
                    if base <= 0.4 {
                        self.semantic.number("qualityMin", 0.7)
                    } else if base >= 0.7 {
                        self.semantic.number("qualityMax", 0.95)
                    } else {
                        self.semantic.number("qualityMin", 0.7)
                            + (base - 0.4) * self.semantic.number("qualityScale", 0.833)
                    }
                } else {
                    base * 0.8
                });
                if valid {
                    return vec![];
                }
            }
        }
        if self.is_embedding() {
            self.semantic.update_gaps(&self.kb);
            let links = self
                .pending
                .iter()
                .filter(|l| !self.crawled.contains(&l.url) && self.allowed(&l.url))
                .map(|l| {
                    let parent = self
                        .kb
                        .iter()
                        .find(|r| r["url"].as_str() == l.source_url.as_deref());
                    let mut parts = vec![];
                    for value in [
                        link_value(l, "text"),
                        link_value(l, "title"),
                        l.metadata
                            .get("headData")
                            .and_then(|v| v.pointer("/meta/description"))
                            .and_then(Value::as_str),
                        l.metadata
                            .get("headData")
                            .and_then(|v| v.pointer("/meta/keywords"))
                            .and_then(Value::as_str),
                    ] {
                        if let Some(v) = value.filter(|s| !s.is_empty()) {
                            parts.push(v.to_owned());
                        }
                    }
                    if parts.is_empty()
                        && let Some(parent) = parent
                    {
                        for key in ["title", "description", "keywords"] {
                            if let Some(s) = parent["data"]["metadata"][key]
                                .as_str()
                                .filter(|s| !s.is_empty())
                            {
                                parts.push(s.to_owned());
                            }
                        }
                    }
                    parts.push(
                        url::Url::parse(&l.url)
                            .map(|u| u.path().replace(['-', '_'], " "))
                            .unwrap_or_else(|_| l.url.clone()),
                    );
                    (l.url.clone(), parts.join(" "))
                })
                .collect::<Vec<_>>();
            self.semantic.embed_links(&links);
        }
        let mut ranked = self
            .pending
            .iter()
            .filter(|l| !self.crawled.contains(&l.url) && self.allowed(&l.url))
            .map(|l| (l.clone(), self.score(l)))
            .collect::<Vec<_>>();
        ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
        if ranked
            .first()
            .is_none_or(|r| r.1 < num(&self.options.crawl, "minGainThreshold", 0.05))
        {
            return vec![];
        }
        let top = num(&self.options.crawl, "topKLinks", 3.0);
        let take = if top < 0.0 {
            ranked.len().saturating_sub((-top) as usize)
        } else {
            top as usize
        };
        ranked.into_iter().take(take).map(|r| r.0).collect()
    }
    fn score(&self, link: &Link) -> f64 {
        let query = tokenize(&self.options.query)
            .into_iter()
            .collect::<HashSet<_>>();
        let tokens = tokenize(&link.url);
        let overlap = if query.is_empty() {
            0.0
        } else {
            tokens.iter().filter(|t| query.contains(*t)).count() as f64 / query.len() as f64
        };
        let (title, content) = link
            .source_url
            .as_ref()
            .and_then(|u| self.signals.get(u))
            .copied()
            .unwrap_or_default();
        let novelty = if tokens.is_empty() {
            0.0
        } else {
            tokens
                .iter()
                .filter(|t| !self.stats.tf.contains_key(*t))
                .count() as f64
                / tokens.len() as f64
        };
        let url = link.url.to_lowercase();
        let mut authority: f64 = 0.5;
        for (paths, weight) in [
            (["/docs/", "/documentation/"], 0.2),
            (["/api/", "/reference/"], 0.2),
            (["/guide/", "/tutorial/"], 0.1),
        ] {
            if paths.iter().any(|p| url.contains(p)) {
                authority += weight;
            }
        }
        if url.ends_with(".pdf") {
            authority += 0.1;
        }
        if [".jpg", ".png", ".gif"].iter().any(|e| url.ends_with(e)) {
            authority -= 0.3;
        }
        0.35 * overlap
            + 0.25 * title
            + 0.2 * content
            + 0.05 * novelty
            + 0.05 * authority.clamp(0.0, 1.0)
            + if self.is_embedding() {
                self.semantic.boost(&link.url, &self.kb)
            } else {
                0.0
            }
    }
    pub fn end_batch(&mut self) {
        self.depth += 1;
        self.save_state();
    }
    pub fn metrics(&self) -> Value {
        let mut metrics = self.metrics.clone();
        metrics["confidence"] = json!(self.confidence);
        metrics["pagesCrawled"] = json!(self.pages);
        metrics["newTermsHistory"] = json!(self.stats.history);
        if self.depth > 0 {
            metrics["depthReached"] = json!(self.depth);
        }
        metrics
    }
    fn save_state(&self) {
        let Some(path) = self.options.persistence["saveStatePath"]
            .as_str()
            .filter(|s| !s.is_empty())
        else {
            return;
        };
        let crawled = &self.crawled_order;
        let payload = json!({"query":self.options.query,"crawled":crawled,"pending":self.pending,"kbUrls":self.kb.iter().map(|r|r["url"].clone()).collect::<Vec<_>>(),"strategy":self.options.strategy.as_deref().unwrap_or("lexical"),"trainQueries":self.semantic.train_queries,"valQueries":self.semantic.val_queries,"queryEmbedding":self.semantic.query,"coverageShape":self.semantic.coverage_shape,"semanticGaps":self.semantic.gaps,"consistencyScore":self.consistency_score,"termFrequencies":self.stats.tf,"documentFrequencies":self.stats.df,"documentsWithTerms":self.stats.documents_with_terms(),"totalDocuments":self.stats.documents,"metrics":self.metrics()});
        let write = || -> anyhow::Result<()> {
            let path = std::path::Path::new(path);
            if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(path, serde_json::to_vec_pretty(&payload)?)?;
            Ok(())
        };
        let _ = write();
    }
}
#[cfg(test)]
mod tests {
    fn self_round(value: serde_json::Value) -> serde_json::Value {
        use serde_json::Value;
        match value {
            Value::Number(n) => serde_json::json!((n.as_f64().unwrap() * 1e10).round() / 1e10),
            Value::Array(v) => Value::Array(v.into_iter().map(self_round).collect()),
            Value::Object(v) => {
                Value::Object(v.into_iter().map(|(k, v)| (k, self_round(v))).collect())
            }
            v => v,
        }
    }

    use super::*;
    #[test]
    fn reference_smart_traversal() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/smart-contract.json")).unwrap();
        for case in cases {
            let root = case["root"].as_str().unwrap();
            let options: Options = serde_json::from_value(case["options"].clone()).unwrap();
            let stream = options.stream;
            let mut state = State::new(root, options).unwrap();
            if case["provider"] == "fixture" {
                state.semantic.embed = |_, inputs| {
                    Ok(inputs
                        .iter()
                        .map(|s| {
                            let s = s.to_lowercase();
                            vec![
                                if s.contains("fish") { 1.0 } else { 0.0 },
                                if s.contains("chips") { 1.0 } else { 0.0 },
                                1.0,
                            ]
                        })
                        .collect())
                };
                state.semantic.generate = |_, _| {
                    Ok(r#"["fish recipe","chips recipe","fish guide","other recipe"]"#.into())
                };
            }
            if case["saved"].is_object() {
                state.restore(&case["saved"]);
            }
            let mut calls = vec![];
            let mut expected = vec![];
            if state.needs_seed(root) {
                calls.push(vec![root.to_owned()]);
                let mut seed = case["pages"][root].clone();
                state.receive(
                    &mut seed,
                    &Link {
                        url: root.into(),
                        depth: 0,
                        source_url: None,
                        ..Default::default()
                    },
                );
                if !stream {
                    expected.push(seed);
                }
            }
            loop {
                let batch = state.next_batch();
                if batch.is_empty() {
                    break;
                }
                calls.push(batch.iter().map(|l| l.url.clone()).collect());
                for item in &batch {
                    let link = batch.iter().find(|l| l.url == item.url).unwrap();
                    let mut result = case["pages"][&link.url].clone();
                    state.receive(&mut result, link);
                    expected.push(result);
                    if state.page_limit() {
                        break;
                    }
                }
                state.end_batch();
            }
            assert_eq!(
                self_round(
                    json!({"coverageShape":state.semantic.coverage_shape,"semanticGaps":state.semantic.gaps,"queryEmbedding":state.semantic.query,"trainQueries":state.semantic.train_queries,"valQueries":state.semantic.val_queries,"consistencyScore":state.consistency_score})
                ),
                self_round(case["semanticState"].clone()),
                "semantic state {}",
                case["options"]
            );
            assert_eq!(
                self_round(state.metrics()),
                self_round(case["metrics"].clone()),
                "metrics options {}",
                case["options"]
            );
            assert_eq!(json!(calls), case["calls"], "options {}", case["options"]);
            assert_eq!(
                json!(expected),
                case["expected"],
                "options {}",
                case["options"]
            );
        }
    }
}

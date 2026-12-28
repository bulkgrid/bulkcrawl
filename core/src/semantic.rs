//! Semantic smart-crawl state; provider functions are injectable for parity tests.
use crate::cosine::similarity;
use serde_json::Value;
use std::collections::HashMap;
pub type Embed = fn(&str, &[String]) -> anyhow::Result<Vec<Vec<f64>>>;
pub type Generate = fn(&str, &str) -> anyhow::Result<String>;
pub struct Semantic {
    pub embed: Embed,
    pub generate: Generate,
    pub config: Value,
    pub ready: bool,
    pub coverage_shape: Value,
    pub gaps: Value,
    pub query: Option<Vec<f64>>,
    pub train_queries: Vec<String>,
    pub val_queries: Vec<String>,
    pub train: Vec<Vec<f64>>,
    pub validation: Vec<Vec<f64>>,
    pub documents: HashMap<String, Vec<f64>>,
    pub links: HashMap<String, Vec<f64>>,
}
impl Semantic {
    pub fn new(config: Value) -> Self {
        Self {
            embed: crate::ai::embeddings,
            generate: crate::ai::generate,
            config,
            ready: false,
            coverage_shape: Value::Null,
            gaps: serde_json::json!([]),
            query: None,
            train_queries: vec![],
            val_queries: vec![],
            train: vec![],
            validation: vec![],
            documents: HashMap::new(),
            links: HashMap::new(),
        }
    }
    pub fn number(&self, key: &str, default: f64) -> f64 {
        self.config[key].as_f64().unwrap_or(default)
    }
    fn model(&self) -> &str {
        self.config["model"]
            .as_str()
            .unwrap_or("text-embedding-3-small")
    }
    pub fn prepare(&mut self, query: &str) {
        if self.ready {
            return;
        }
        self.ready = true;
        self.query = (self.embed)(self.model(), &[query.into()])
            .ok()
            .and_then(|v| v.into_iter().next());
        let n = self.number("nQueryVariations", 10.0).max(4.0) as usize;
        let prompt = format!(
            "Generate {n} variations of this query exploring different phrasings and nearby intents:\n'{query}'\nReturn as a JSON array of strings."
        );
        let variations = (self.generate)("gpt-4o-mini", &prompt)
            .ok()
            .and_then(|s| {
                let a = s.find('[')?;
                let b = s.rfind(']')?;
                serde_json::from_str::<Vec<Value>>(&s[a..=b]).ok()
            })
            .unwrap_or_default();
        let mut unique = vec![query.to_owned()];
        for value in variations {
            if let Some(v) = value.as_str().map(str::trim).filter(|s| !s.is_empty())
                && !unique.iter().any(|s| s == v)
            {
                unique.push(v.into());
            }
        }
        unique.truncate(n);
        let cut = ((unique.len() as f64 * 0.8).floor() as usize)
            .max(2)
            .min(unique.len());
        self.train_queries = unique[..cut].to_vec();
        self.val_queries = unique[cut..].to_vec();
        if let (Ok(train), Ok(validation)) = (
            (self.embed)(self.model(), &self.train_queries),
            if self.val_queries.is_empty() {
                Ok(vec![])
            } else {
                (self.embed)(self.model(), &self.val_queries)
            },
        ) {
            self.coverage_shape = coverage_shape(&train);
            self.train = train;
            self.validation = validation;
        }
    }
    pub fn add(&mut self, url: &str, text: &str, kb: &[Value]) {
        if text.is_empty() || self.documents.contains_key(url) {
            return;
        }
        let input = truncate(text, 5000);
        if let Ok(vectors) = (self.embed)(self.model(), &[input])
            && let Some(candidate) = vectors.into_iter().next()
        {
            let docs = self.docs(kb);
            let best = best(&candidate, &docs);
            if docs.is_empty()
                || best
                    < self
                        .number("duplicateSimilarityThreshold", 0.9)
                        .clamp(0.0, 1.0)
            {
                self.documents.insert(url.into(), candidate);
            }
        }
    }
    fn docs<'a>(&'a self, kb: &[Value]) -> Vec<&'a Vec<f64>> {
        kb.iter()
            .filter_map(|r| r["url"].as_str().and_then(|url| self.documents.get(url)))
            .collect()
    }
    pub fn coverage(&self, kb: &[Value], validation: bool) -> f64 {
        let docs = self.docs(kb);
        if docs.is_empty() {
            return 0.0;
        }
        let fallback = self.query.iter().cloned().collect::<Vec<_>>();
        let queries = if validation {
            &self.validation
        } else if self.train.is_empty() {
            &fallback
        } else {
            &self.train
        };
        if queries.is_empty() {
            return 0.0;
        }
        let scores = queries
            .iter()
            .map(|q| {
                if validation {
                    docs.iter()
                        .map(|d| similarity(q, d))
                        .fold(f64::NEG_INFINITY, f64::max)
                } else {
                    best(q, &docs)
                }
            })
            .collect::<Vec<_>>();
        if !validation && let Some(tau) = self.config["coverageTau"].as_f64() {
            return scores.iter().filter(|s| **s >= tau.clamp(0.0, 1.0)).count() as f64
                / scores.len() as f64;
        }
        (scores.iter().sum::<f64>() / scores.len() as f64).clamp(0.0, 1.0)
    }
    pub fn update_gaps(&mut self, kb: &[Value]) {
        let docs = self.docs(kb);
        let mut gaps = if docs.is_empty() {
            vec![]
        } else {
            self.train
                .iter()
                .filter_map(|q| {
                    let score = 0.3 - best(q, &docs);
                    (score > 0.0).then(|| serde_json::json!({"point":q,"score":score}))
                })
                .collect::<Vec<_>>()
        };
        gaps.sort_by(|a, b| {
            b["score"]
                .as_f64()
                .unwrap()
                .total_cmp(&a["score"].as_f64().unwrap())
        });
        self.gaps = serde_json::json!(gaps);
    }
    pub fn embed_links(&mut self, links: &[(String, String)]) {
        let pending = links
            .iter()
            .filter(|(url, _)| !self.links.contains_key(url))
            .collect::<Vec<_>>();
        if pending.is_empty() {
            return;
        }
        let inputs = pending
            .iter()
            .map(|(_, text)| truncate(text, 2000))
            .collect::<Vec<_>>();
        if let Ok(vectors) = (self.embed)(self.model(), &inputs) {
            for ((url, _), v) in pending.into_iter().zip(vectors) {
                self.links.insert(url.clone(), v);
            }
        }
    }
    pub fn boost(&self, url: &str, kb: &[Value]) -> f64 {
        let Some(link) = self.links.get(url) else {
            return 0.0;
        };
        let docs = self.docs(kb);
        let mut total = 0.0;
        let mut weight = 0.0;
        if !docs.is_empty() {
            for query in &self.train {
                let gap = 0.3 - best(query, &docs);
                if gap > 0.0 {
                    total += gap * similarity(link, query);
                    weight += gap;
                }
            }
        }
        let best = best(link, &docs);
        let threshold = self
            .number("duplicateSimilarityThreshold", 0.9)
            .clamp(0.0, 1.0);
        let penalty = if best >= threshold {
            (best - threshold) * 0.5
        } else {
            0.0
        };
        (if weight > 0.0 {
            0.1 * total / weight
        } else {
            0.0
        }) - penalty
    }
}
fn best(query: &[f64], docs: &[&Vec<f64>]) -> f64 {
    docs.iter()
        .map(|d| similarity(query, d))
        .fold(0.0, f64::max)
}
fn truncate(s: &str, n: usize) -> String {
    String::from_utf16_lossy(&s.encode_utf16().take(n).collect::<Vec<_>>())
}

fn coverage_shape(vectors: &[Vec<f64>]) -> Value {
    if vectors.len() < 3 {
        return Value::Null;
    }
    let dimensions = vectors[0].len();
    let count = vectors.len() as f64;
    let center = (0..dimensions)
        .map(|i| {
            vectors
                .iter()
                .map(|v| v.get(i).copied().unwrap_or(0.0))
                .sum::<f64>()
                / count
        })
        .collect::<Vec<_>>();
    let std = (0..dimensions)
        .map(|i| {
            (vectors
                .iter()
                .map(|v| (v.get(i).copied().unwrap_or(0.0) - center[i]).powi(2))
                .sum::<f64>()
                / count)
                .sqrt()
        })
        .collect::<Vec<_>>();
    let radius = vectors
        .iter()
        .map(|v| {
            (0..dimensions)
                .map(|i| (v.get(i).copied().unwrap_or(0.0) - center[i]).powi(2))
                .sum::<f64>()
                .sqrt()
        })
        .fold(0.0, f64::max);
    serde_json::json!({"center":center,"std":std,"radius":radius})
}

//! Native lexical scoring shared by content filtering and smart crawling.
use crate::content::{Node, space};
use std::collections::{HashMap, HashSet};
pub fn tokenize(text: &str) -> Vec<String> {
    text.to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || space(c) {
                c
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split(space)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}
pub(crate) const STOP: &str = "a an and are as at be but by for if in into is it no not of on or such that the their then there these they this to was will with";
pub fn bm25(docs: &[Vec<String>], query: &[String]) -> Vec<f64> {
    let n = docs.len() as f64;
    if docs.is_empty() {
        return vec![];
    }
    let average = docs.iter().map(|d| d.len().max(1) as f64).sum::<f64>() / n;
    let mut seen = HashSet::new();
    let terms = query.iter().filter(|t| seen.insert(*t)).collect::<Vec<_>>();
    docs.iter()
        .map(|doc| {
            let mut score = 0.0;
            for term in &terms {
                let tf = doc.iter().filter(|t| *t == *term).count() as f64;
                if tf == 0.0 {
                    continue;
                }
                let df = docs.iter().filter(|d| d.contains(term)).count() as f64;
                let idf = (1.0 + (n - df + 0.5) / (df + 0.5)).ln();
                score += idf
                    * ((tf * 2.5) / (tf + 1.5 * (0.25 + 0.75 * doc.len().max(1) as f64 / average)));
            }
            score
        })
        .collect()
}
pub(crate) fn weight(tag: &str) -> f64 {
    match tag {
        "h1" => 5.0,
        "h2" => 4.0,
        "h3" => 3.0,
        "title" => 4.0,
        "strong" | "blockquote" | "code" => 2.0,
        "b" | "em" | "pre" | "th" => 1.5,
        _ => 1.0,
    }
}
pub fn blocks(root: &Node, min_words: usize) -> Vec<&Node> {
    let mut nodes = vec![];
    root.elements(&mut nodes);
    let Some(body) = nodes.iter().find(|n| n.name == "body") else {
        return vec![];
    };
    let mut children = vec![];
    for n in &body.children {
        n.elements(&mut children);
    }
    let negative =
        regex::Regex::new("(?i)(nav|footer|header|sidebar|ads|comment|promo|advert|social|share)")
            .unwrap();
    children
        .into_iter()
        .filter(|node| {
            let meaningful = [
                "article",
                "main",
                "section",
                "div",
                "p",
                "blockquote",
                "pre",
                "code",
                "ul",
                "ol",
                "li",
                "dl",
                "dt",
                "dd",
                "table",
                "thead",
                "tbody",
                "tr",
                "td",
                "th",
                "h1",
                "h2",
                "h3",
                "h4",
                "h5",
                "h6",
                "figure",
                "figcaption",
                "details",
                "summary",
            ]
            .contains(&node.name.as_str());
            meaningful
                && !negative.is_match(&format!(
                    "{} {}",
                    node.attr("class").unwrap_or(""),
                    node.attr("id").unwrap_or("")
                ))
                && node.text().split(space).filter(|s| !s.is_empty()).count() >= min_words
        })
        .collect()
}
pub fn html_scores(html: &str, query: &str) -> (f64, f64) {
    let root = crate::content::parser::parse(html);
    let blocks = blocks(&root, 2);
    if blocks.is_empty() {
        return (0.0, 0.0);
    }
    let mut nodes = vec![];
    root.elements(&mut nodes);
    let mut preview = vec![];
    for tag in ["title", "h1"] {
        if let Some(node) = nodes.iter().find(|n| n.name == tag) {
            preview.push(node.text());
        }
    }
    for name in ["keywords", "description"] {
        if let Some(text) = nodes
            .iter()
            .find(|n| n.name == "meta" && n.attr("name") == Some(name))
            .and_then(|n| n.attr("content"))
        {
            preview.push(text.into());
        }
    }
    let stop = STOP.split(' ').collect::<HashSet<_>>();
    let normalize = |text: &str| {
        tokenize(text)
            .into_iter()
            .filter(|t| !stop.contains(t.as_str()))
            .collect::<Vec<_>>()
    };
    let docs = blocks
        .iter()
        .map(|n| normalize(&n.text()))
        .collect::<Vec<_>>();
    let weighted = |q: &str| {
        bm25(&docs, &normalize(q))
            .into_iter()
            .zip(&blocks)
            .map(|(score, node)| score * weight(&node.name))
            .collect::<Vec<_>>()
    };
    let body = weighted(query);
    let preview = weighted(&preview.join(" "));
    (
        body.iter().sum::<f64>() / body.len() as f64,
        preview.into_iter().fold(0.0, f64::max),
    )
}
#[derive(Default)]
pub struct Statistics {
    pub tf: HashMap<String, usize>,
    pub df: HashMap<String, usize>,
    pub documents: usize,
    pub history: Vec<usize>,
    terms: Vec<HashSet<String>>,
    pub term_documents: HashMap<String, Vec<usize>>,
}
impl Statistics {
    pub fn add(&mut self, text: &str) {
        let tokens = tokenize(text);
        let mut new = 0;
        for token in &tokens {
            let count = self.tf.entry(token.clone()).or_default();
            if *count == 0 {
                new += 1;
            }
            *count += 1;
        }
        let unique = tokens.into_iter().collect::<HashSet<_>>();
        for term in &unique {
            *self.df.entry(term.clone()).or_default() += 1;
            self.term_documents
                .entry(term.clone())
                .or_default()
                .push(self.documents);
        }
        self.terms.push(unique);
        self.documents += 1;
        self.history.push(new);
    }
    pub fn documents_with_terms(&self) -> HashMap<String, Vec<usize>> {
        self.term_documents.clone()
    }
    pub fn coverage(&self, query: &str) -> f64 {
        if self.documents == 0 {
            return 0.0;
        }
        let query = tokenize(query).into_iter().collect::<HashSet<_>>();
        let max = self.tf.values().copied().max().unwrap_or(0) as f64;
        if query.is_empty() || max == 0.0 {
            return 0.0;
        }
        let score = query
            .iter()
            .map(|t| {
                let tf = *self.tf.get(t).unwrap_or(&0) as f64;
                let df = *self.df.get(t).unwrap_or(&0) as f64;
                df / self.documents as f64 * (1.0 + 0.5 * (1.0 + tf).ln() / (1.0 + max).ln())
            })
            .sum::<f64>();
        (score / query.len() as f64).sqrt().min(1.0)
    }
    pub fn consistency(&self) -> f64 {
        if self.terms.len() < 2 {
            return 1.0;
        }
        let mut total = 0.0;
        let mut count = 0;
        for (i, a) in self.terms.iter().enumerate() {
            for b in self.terms.iter().skip(i + 1) {
                if !a.is_empty() && !b.is_empty() {
                    total += a.intersection(b).count() as f64 / a.union(b).count() as f64;
                    count += 1;
                }
            }
        }
        if count == 0 {
            0.0
        } else {
            total / count as f64
        }
    }
    pub fn saturation(&self) -> f64 {
        if self.history.len() < 4 {
            return 0.0;
        }
        let mid = self.history.len() / 2;
        let older = self.history[..mid].iter().sum::<usize>() as f64 / mid as f64;
        let recent =
            self.history[mid..].iter().sum::<usize>() as f64 / (self.history.len() - mid) as f64;
        (recent / older.max(1e-6)).clamp(0.0, 1.0)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    #[test]
    fn reference_relevance() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/relevance-contract.json")).unwrap();
        for case in cases {
            let query = case["query"].as_str().unwrap();
            if case["kind"] == "html" {
                let (body, preview) = html_scores(case["html"].as_str().unwrap(), query);
                assert!(
                    (body - case["expected"]["bodyScore"].as_f64().unwrap()).abs() < 1e-12,
                    "{case}: {body}"
                );
                assert!(
                    (preview - case["expected"]["previewScore"].as_f64().unwrap()).abs() < 1e-12,
                    "{case}: {preview}"
                );
            } else {
                let mut stats = Statistics::default();
                for doc in case["docs"].as_array().unwrap() {
                    stats.add(doc.as_str().unwrap());
                }
                assert_eq!(json!(stats.tf), case["expected"]["tf"]);
                assert_eq!(json!(stats.df), case["expected"]["df"]);
                assert_eq!(json!(stats.history), case["expected"]["history"]);
                assert!(
                    (stats.coverage(query) - case["expected"]["coverage"].as_f64().unwrap()).abs()
                        < 1e-12
                );
                assert!(
                    (stats.consistency() - case["expected"]["consistency"].as_f64().unwrap()).abs()
                        < 1e-12
                );
            }
        }
    }
}

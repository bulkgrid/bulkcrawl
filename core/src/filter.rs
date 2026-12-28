//! Native filters used by the reference HTML processing path.
use crate::content::{self, Node, trim};
#[cfg(test)]
use serde_json::{Value, json};
fn inner(node: &Node) -> String {
    node.children.iter().map(content::html).collect()
}
fn len(text: &str) -> f64 {
    text.encode_utf16().count() as f64
}
fn excluded(node: &Node) -> bool {
    static NEG: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new("(?i)(nav|footer|header|sidebar|ads|comment|promo|advert|social|share)")
            .unwrap()
    });
    [
        "nav", "footer", "header", "aside", "script", "style", "form", "iframe", "noscript",
    ]
    .contains(&node.name.as_str())
        || NEG.is_match(&format!(
            "{} {}",
            node.attr("class").unwrap_or(""),
            node.attr("id").unwrap_or("")
        ))
}
fn prune(node: &mut Node) -> bool {
    if node.node_type != 1 {
        return true;
    }
    if excluded(node) {
        return false;
    }
    let text = node.text();
    let text_len = len(trim(&text));
    let html_len = len(&inner(node)).max(1.0);
    let links = node
        .children
        .iter()
        .filter(|n| n.name == "a")
        .map(Node::text)
        .collect::<String>();
    let link_ratio = if text_len == 0.0 {
        0.0
    } else {
        len(trim(&links)) / text_len
    };
    let weight = match node.name.as_str() {
        "p" | "section" | "h3" => 1.0,
        "article" => 1.5,
        "span" => 0.3,
        "h1" => 1.2,
        "h2" => 1.1,
        "h4" => 0.9,
        "h5" => 0.8,
        "h6" => 0.7,
        _ => 0.5,
    };
    let score = 0.4 * text_len / html_len
        + 0.2 * (1.0 - link_ratio)
        + 0.2 * weight
        + 0.1 * (text_len + 1.0).ln();
    if score < 0.48 {
        return false;
    }
    node.children.retain_mut(prune);
    true
}
/// The public TypeScript processor forwards strategy and userQuery only; its
/// declared bm25/prune tuning options do not reach ContentFilter.run.
pub fn run(html: &str, strategy: &str, query: &str) -> String {
    if strategy == "llm" {
        return crate::llm_filter::native(html, query);
    }
    if html.is_empty() || !matches!(strategy, "prune" | "bm25") {
        return html.into();
    }
    let mut root = content::parser::parse(html);
    if strategy == "prune" {
        fn walk(node: &mut Node) {
            node.children.retain_mut(|child| {
                if child.name == "body" {
                    prune(child)
                } else {
                    walk(child);
                    true
                }
            });
        }
        walk(&mut root);
        let mut nodes = vec![];
        root.elements(&mut nodes);
        let body = nodes
            .iter()
            .find(|n| n.name == "body")
            .map(|n| inner(n))
            .filter(|s| !s.is_empty());
        return trim(&body.unwrap_or_else(|| content::html(&root))).into();
    }
    let blocks = crate::relevance::blocks(&root, 2);
    if blocks.is_empty() {
        return html.into();
    }
    let mut query = trim(query).to_owned();
    if query.is_empty() {
        let mut nodes = vec![];
        root.elements(&mut nodes);
        let mut parts = vec![];
        for tag in ["title", "h1"] {
            if let Some(n) = nodes.iter().find(|n| n.name == tag) {
                let t = n.text();
                if !t.is_empty() {
                    parts.push(t);
                }
            }
        }
        for key in ["keywords", "description"] {
            if let Some(t) = nodes
                .iter()
                .find(|n| n.name == "meta" && n.attr("name") == Some(key))
                .and_then(|n| n.attr("content"))
                .filter(|t| !t.is_empty())
            {
                parts.push(t.into());
            }
        }
        query = parts.join(" ");
        if parts.is_empty()
            && let Some(t) = nodes
                .iter()
                .filter(|n| n.name == "p")
                .map(|n| n.text())
                .find(|t| len(trim(t)) > 150.0)
        {
            query =
                String::from_utf16_lossy(&trim(&t).encode_utf16().take(200).collect::<Vec<_>>());
        }
    }
    if query.is_empty() {
        return html.into();
    }
    let normalize = |text: &str| {
        crate::relevance::tokenize(text)
            .into_iter()
            .filter(|t| !crate::relevance::STOP.split(' ').any(|s| s == t))
            .collect::<Vec<_>>()
    };
    let docs = blocks
        .iter()
        .map(|n| normalize(&n.text()))
        .collect::<Vec<_>>();
    let scores = crate::relevance::bm25(&docs, &normalize(&query));
    let selected = blocks
        .iter()
        .zip(scores)
        .filter(|(n, s)| s * crate::relevance::weight(&n.name) >= 1.0)
        .map(|(n, _)| content::html(n))
        .collect::<Vec<_>>();
    if selected.is_empty() {
        html.into()
    } else {
        selected.join("\n")
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reference_filters() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/filter-contract.json")).unwrap();
        for case in cases {
            assert_eq!(
                json!(run(
                    case["html"].as_str().unwrap(),
                    case["strategy"].as_str().unwrap(),
                    case["query"].as_str().unwrap()
                )),
                case["expected"],
                "{case}"
            );
        }
    }
}

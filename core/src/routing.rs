//! HTTP probe routing, following WebCrawler.shouldFallbackToBrowser.
use crate::{
    access::{self, AccessResponse},
    content,
    contract::{CrawlOptions, Format},
};
use regex::Regex;
use std::sync::LazyLock;

pub fn is_html(response: &AccessResponse) -> bool {
    let kind = response
        .content_type
        .as_deref()
        .unwrap_or("")
        .to_lowercase();
    if kind.contains("text/html") || kind.contains("application/xhtml+xml") {
        return true;
    }
    let text = response.content.trim_start_matches(content::space);
    ["<!doctype html", "<html", "<body"].iter().any(|prefix| {
        text.get(..prefix.len())
            .is_some_and(|s| s.eq_ignore_ascii_case(prefix))
    })
}
pub fn needs_browser(response: &AccessResponse, options: &CrawlOptions, requested: &str) -> bool {
    matches!(prepare(response, options, requested), Route::Browser)
}

/// Keep the content check's work when HTTP can satisfy the crawl.
pub enum Route {
    Browser,
    Http(Option<content::PreparedHtml>),
}

pub fn prepare(response: &AccessResponse, options: &CrawlOptions, requested: &str) -> Route {
    if options.http_only {
        return Route::Http(None);
    }
    let block = access::detect_access_block(response, Some(requested));
    if response.status == Some(429)
        || block
            .as_ref()
            .is_some_and(|_| !access::is_browser_challenge(block.as_ref()))
    {
        return Route::Http(None);
    }
    if options.defer_challenge_to_proxy && access::is_browser_challenge(block.as_ref()) {
        return Route::Http(None);
    }
    if block.is_some()
        || content::trim(&response.content).is_empty()
        || response.status.is_some_and(|s| s >= 500)
    {
        return Route::Browser;
    }
    if !is_html(response) {
        return Route::Http(None);
    }
    static CHUNKS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?i)chunk[a-z0-9_-]*\.js|app\.[0-9a-f]{6,}\.js|main\.[0-9a-f]{6,}\.js")
            .unwrap()
    });
    if CHUNKS.is_match(&response.content)
        || [
            "/_next/static/chunks/pages/",
            "BAILOUT_TO_CLIENT_SIDE_RENDERING",
            "webpack-runtime-",
            "gatsby-chunk-mapping",
            "window.___gatsby",
            ".createElementNS",
            ".removeChild",
            ".insertBefore",
            ".createElement",
            ".setAttribute",
            ".createTextNode",
            ".replaceChildren",
            ".prepend",
            ".append",
            ".appendChild",
            ".write",
        ]
        .iter()
        .any(|s| response.content.contains(s))
    {
        return Route::Browser;
    }
    if options.formats.contains(&Format::Markdown) || options.formats.contains(&Format::CleanHtml) {
        return match content::PreparedHtml::prepare(&response.content, options) {
            Some(prepared) => Route::Http(Some(prepared)),
            None => Route::Browser,
        };
    }
    Route::Http(None)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_reference_routing_contract() {
        let cases: serde_json::Value =
            serde_json::from_str(include_str!("../../tests/http-routing-contract.json")).unwrap();
        for case in cases.as_array().unwrap() {
            let response = serde_json::from_value(case["response"].clone()).unwrap();
            let options = serde_json::from_value(case["options"].clone()).unwrap();
            assert_eq!(
                needs_browser(&response, &options, "https://example.com/"),
                case["expected"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }
}

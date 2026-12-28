use crate::{
    access::{self, AccessResponse},
    content::{self, ContentData},
    contract::{CrawlData, CrawlOptions, Format},
};
use serde_json::json;

pub(crate) fn title(markdown: &str) -> Option<String> {
    use regex::Regex;
    use std::sync::LazyLock;
    static FRONT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?m)^---\s*$[\s\S]*?^title:\s*["']?(.+?)["']?\s*$[\s\S]*?^---\s*$"#).unwrap()
    });
    static HEADING: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^#\s+(.+)$").unwrap());
    static LINK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\[([^\]]+)\]\([^)]*\)").unwrap());
    let capture = FRONT
        .captures(markdown)
        .or_else(|| HEADING.captures(markdown))?;
    let text = LINK.replace_all(capture.get(1)?.as_str(), "$1");
    let text = content::trim(&text);
    (!text.is_empty()).then(|| text.to_owned())
}

pub fn direct_metadata(url: &str, status: i64, elapsed: u64) -> serde_json::Value {
    let mut metadata = content::metadata(&content::Node::default(), url);
    metadata.as_object_mut().unwrap().retain(|key, _| {
        !key.starts_with("twitter") && !["headings", "metaTags", "jsonld"].contains(&key.as_str())
    });
    metadata["statusCode"] = json!(status);
    metadata["responseTime"] = json!(elapsed);
    metadata
}

pub fn data(
    requested: &str,
    response: AccessResponse,
    options: &CrawlOptions,
    elapsed: u64,
) -> CrawlData {
    data_prepared(requested, response, options, elapsed, None)
}

pub fn data_prepared(
    requested: &str,
    response: AccessResponse,
    options: &CrawlOptions,
    elapsed: u64,
    prepared: Option<content::PreparedHtml>,
) -> CrawlData {
    let mut response = response;
    let status = response.status.unwrap_or(200);
    let redirected = response
        .redirected_url
        .clone()
        .unwrap_or_else(|| requested.into());
    let block = access::detect_access_block(&response, Some(requested));
    let kind = response
        .content_type
        .as_deref()
        .unwrap_or("")
        .to_lowercase();
    let direct_text = !crate::routing::is_html(&response)
        && [
            "text/markdown",
            "text/x-markdown",
            "application/markdown",
            "text/plain",
        ]
        .iter()
        .any(|k| kind.contains(k));
    let mut content = if block.is_some() || status >= 400 {
        ContentData {
            metadata: Some(direct_metadata(requested, status, elapsed)),
            ..Default::default()
        }
    } else if direct_text {
        let mut metadata = direct_metadata(&redirected, status, elapsed);
        metadata["canonical"] = json!(redirected);
        metadata["markdownSource"] = json!("http");
        metadata["statusCode"] = json!(status);
        metadata["responseTime"] = json!(elapsed);
        metadata["title"] = json!(title(&response.content));
        let mut result = ContentData {
            metadata: Some(metadata),
            ..Default::default()
        };
        if options.formats.contains(&Format::Markdown) {
            result.markdown = Some(response.content.clone().into());
        }
        if options.formats.contains(&Format::Links) {
            result.links = Some(vec![]);
        }
        if options.formats.contains(&Format::Text) {
            let html = if kind.contains("text/plain") {
                format!(
                    "<pre>{}</pre>",
                    response
                        .content
                        .replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;")
                )
            } else {
                let mut output = String::new();
                pulldown_cmark::html::push_html(
                    &mut output,
                    pulldown_cmark::Parser::new_ext(
                        &response.content,
                        pulldown_cmark::Options::ENABLE_TABLES
                            | pulldown_cmark::Options::ENABLE_STRIKETHROUGH
                            | pulldown_cmark::Options::ENABLE_TASKLISTS,
                    ),
                );
                output
            };
            result.text = Some(content::text(&content::parser::parse(&html)).into());
            result.clean_html = Some(html.into());
        }
        result
    } else {
        if let Some(prepared) = prepared {
            content::process_prepared(prepared, requested, &redirected, options, status, elapsed)
        } else if options.formats.contains(&Format::Links)
            && !options
                .formats
                .iter()
                .any(|f| matches!(f, Format::Markdown | Format::Text | Format::CleanHtml))
            && let Some(discovered) = content::discovery::scan(
                &response.content,
                requested,
                &redirected,
                options,
                status,
                elapsed,
            )
        {
            discovered
        } else {
            let tree = content::parser::parse(&response.content);
            let buffer = if options.formats.contains(&Format::RawHtml) {
                String::new()
            } else {
                std::mem::take(&mut response.content)
            };
            content::process_cached(
                tree,
                requested,
                &redirected,
                options,
                status,
                elapsed,
                content::Reuse::Buffer(buffer),
            )
        }
    };
    if let Some(meta) = &mut content.metadata {
        meta["xRobotsTag"] = json!(response.headers.get("x-robots-tag"));
        meta["linkHeader"] = json!(response.headers.get("link"));
    }
    CrawlData {
        content,
        raw_html: (!direct_text
            && block.is_none()
            && status < 400
            && options.formats.contains(&Format::RawHtml))
        .then(|| response.content.into()),
        access_block: block,
        response_headers: Some(response.headers),
        redirected_url: redirected,
        status,
        response_time_ms: elapsed,
        fetch_mode: "http",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routing::{Route, prepare};

    fn response_for(html: &str) -> AccessResponse {
        AccessResponse {
            content: html.into(),
            status: Some(200),
            content_type: Some("text/html".into()),
            ..Default::default()
        }
    }

    #[test]
    fn link_scan_preserves_raw_html_and_falls_back_for_late_base() {
        let url = "https://example.com/start";
        let options: CrawlOptions =
            serde_json::from_str(r#"{"httpOnly":true,"formats":["rawHtml","links"]}"#).unwrap();
        for (prefix, suffix, parses) in [
            ("<base href='items/'>", "", 0),
            ("", "<base href='items/'>", 1),
        ] {
            let html = format!(
                "{prefix}<nav><a href='one'>A &amp; B</a></nav><a href='one'>C</a>{suffix}"
            );
            let mut response = response_for(&html);
            response.redirected_url = Some("https://other.example/dir/page".into());
            content::parser::PARSES.with(|count| count.set(0));
            let result = data(url, response, &options, 7);
            assert_eq!(content::parser::PARSES.with(|count| count.get()), parses);
            assert_eq!(result.raw_html.unwrap().content, html);
            assert!(result.content.markdown.is_none() && result.content.clean_html.is_none());
            let links = result.content.links.unwrap();
            assert_eq!(links.len(), 2);
            assert_eq!(links[0].href, "https://other.example/dir/items/one");
            assert_eq!(links[0].href, links[1].href);
            assert_eq!(links[0].text.as_deref(), Some("A & B"));
            assert_eq!(links[1].text.as_deref(), Some("C"));
        }
    }

    #[test]
    fn reusing_a_large_body_keeps_cleaned_output_and_original_links() {
        let url = "https://example.com/start";
        let html = format!(
            "<script>{}</script><base href='/docs/'><nav><a href='one'>Nav</a></nav>\
             <main><p><a href='two'>日本語</a> <a href='  three  '>More</a></p>\
             <p><a href='http://localhost/test'>Local</a></p></main>",
            "x".repeat(256 * 1024)
        );
        let read = |formats| {
            let opts = serde_json::from_value(json!({"httpOnly":true,"formats": formats})).unwrap();
            data(url, response_for(&html), &opts, 5)
        };
        let article = read(json!(["markdown", "links"]));
        let raw = read(json!(["markdown", "links", "rawHtml"]));
        assert_eq!(raw.raw_html.unwrap().content, html);
        assert!(article.raw_html.is_none());
        assert_eq!(json!(article.content), json!(raw.content));
        assert_eq!(
            json!(article.content.links),
            json!(read(json!(["links"])).content.links)
        );
        let clean = article.content.clean_html.unwrap().content;
        assert!(clean.contains("https://example.com/docs/three"));
        assert!(clean.contains("日本語") && !clean.contains("Nav"));
        assert!(clean.capacity() < 65536);
        assert_eq!(article.content.links.unwrap().len(), 3);
    }

    #[test]
    fn accepted_http_html_is_parsed_and_converted_once() {
        let response = response_for(
            "<html><head><title>Test</title></head><body><p>Useful body</p><a href='https://example.com/next'>Next</a></body></html>",
        );
        let options: CrawlOptions =
            serde_json::from_str(r#"{"formats":["markdown","cleanHtml","text","links"]}"#).unwrap();
        let expected = serde_json::to_value(data(
            "https://example.com/",
            response_for(&response.content),
            &options,
            7,
        ))
        .unwrap();
        content::parser::PARSES.with(|count| count.set(0));
        content::CONVERSIONS.with(|count| count.set(0));
        let Route::Http(prepared) = prepare(&response, &options, "https://example.com/") else {
            panic!("expected HTTP")
        };
        let actual = data_prepared("https://example.com/", response, &options, 7, prepared);
        assert_eq!(serde_json::to_value(actual).unwrap(), expected);
        assert_eq!(content::parser::PARSES.with(|count| count.get()), 1);
        assert_eq!(content::CONVERSIONS.with(|count| count.get()), 1);
    }

    #[test]
    fn prepared_output_preserves_url_filter_and_source_semantics() {
        let url = "https://example.com/docs/page";
        for html in [
            "<h1>Heading</h1><p>Useful text</p><a href='next'>Next</a><img src='/photo.png'>",
            "<head><link rel='canonical' href='https://other.example/base/'></head><p>Body</p><a href='next'>Next</a>",
            "<nav>Navigation</nav><main><p>Article body</p><a href='#section'>Anchor</a></main>",
            "<head><link rel='canonical' href='https://logo.example/'></head><img src='photo.png'>",
        ] {
            for options in [
                serde_json::json!({"formats":["rawHtml","cleanHtml","markdown","text","links"]}),
                serde_json::json!({"formats":["cleanHtml"]}),
                serde_json::json!({"formats":["markdown"],"markdown":{"strategy":{"source":"rawHtml"}}}),
                serde_json::json!({"formats":["markdown"],"filter":{"strategy":"prune"}}),
                serde_json::json!({"formats":["markdown"],"filter":{"strategy":"bm25"},"userQuery":"article"}),
                serde_json::json!({"formats":["markdown"],"includeTags":["nav"],"excludeTags":["img"]}),
            ] {
                let options: CrawlOptions = serde_json::from_value(options).unwrap();
                let response = response_for(html);
                let root = content::parser::parse(html);
                let old_empty = content::trim(&content::markdown(&content::clean(
                    &root,
                    &options.include_tags,
                    &options.exclude_tags,
                )))
                .is_empty();
                match prepare(&response, &options, url) {
                    Route::Browser => assert!(old_empty, "{html}"),
                    Route::Http(prepared) => {
                        assert!(!old_empty, "{html}");
                        let expected = serde_json::to_value(data(
                            url,
                            response_for(&response.content),
                            &options,
                            7,
                        ))
                        .unwrap();
                        let actual = serde_json::to_value(data_prepared(
                            url, response, &options, 7, prepared,
                        ))
                        .unwrap();
                        assert_eq!(actual, expected, "{html}");
                    }
                }
            }
        }
        // Absolute-link rewriting would make this link nonempty; the original
        // fallback check removes the empty fragment anchor and must still win.
        assert!(matches!(
            prepare(
                &response_for("<a href='#section'></a>"),
                &serde_json::from_str("{}").unwrap(),
                url
            ),
            Route::Browser
        ));
    }
}

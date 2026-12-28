//! Direct publisher Markdown probing and result merging.
use crate::{
    content::ContentData,
    contract::{CrawlData, CrawlOptions, Format},
    http::FetchTextResult,
};
use serde_json::json;
pub fn markdown_url(input: &str) -> Option<String> {
    let mut url = url::Url::parse(input).ok()?;
    let path = url.path();
    let path = if path.len() > 1 {
        path.strip_suffix('/').unwrap_or(path)
    } else {
        path
    };
    let path = format!("{path}.md");
    url.set_path(&path);
    url.set_fragment(None);
    Some(url.into())
}
pub fn accepted(response: &FetchTextResult) -> bool {
    if !(200..300).contains(&response.status) {
        return false;
    }
    let kind = response.content_type.as_deref().unwrap_or("");
    let text = crate::content::trim(&response.content).to_lowercase();
    if kind.to_lowercase().contains("application/json")
        || text.is_empty()
        || text.encode_utf16().count() <= 120 && text.contains("not found")
    {
        return false;
    }
    if ["text/plain", "text/markdown", "text/x-markdown"]
        .iter()
        .any(|k| kind.contains(k))
    {
        return true;
    }
    ![
        "<html", "<head", "<body", "<script", "<style", "<div", "<span",
    ]
    .iter()
    .any(|k| text.contains(k))
}
pub fn shortcut(options: &CrawlOptions) -> bool {
    options.use_llms_txt
        && options.formats.contains(&Format::Markdown)
        && !options.formats.iter().any(|f| {
            matches!(
                f,
                Format::CleanHtml | Format::RawHtml | Format::Text | Format::Links
            )
        })
        && options.use_http
        && options.actions.is_empty()
        && options
            .wait_for_selector
            .as_deref()
            .is_none_or(str::is_empty)
        && !options.wait_for_images
        && !options.remove_consent_popups
        && !options.use_interactions
        && options.screenshot.is_none()
        && !options.pdf
        && options.include_tags.is_empty()
        && options.exclude_tags.is_empty()
        && options.filter.is_none()
}
pub fn apply(data: &mut CrawlData, text_url: &str, response: &FetchTextResult) {
    let mut canonical = url::Url::parse(text_url).unwrap();
    let path = canonical.path();
    let path = path[..path.len() - 3].to_owned();
    canonical.set_path(if path.is_empty() { "/" } else { &path });
    canonical.set_query(None);
    canonical.set_fragment(None);
    let canonical = canonical.to_string();
    let title = crate::http_crawl::title(&response.content);
    if data.access_block.is_none()
        && let Some(metadata) = data.content.metadata.as_mut()
    {
        if let Some(title) = title {
            metadata["title"] = json!(title);
        }
    } else {
        let mut metadata = crate::http_crawl::direct_metadata(
            &canonical,
            response.status.into(),
            response.response_time_ms,
        );
        metadata["title"] = json!(title);
        metadata["xRobotsTag"] = json!(response.headers.get("x-robots-tag"));
        metadata["linkHeader"] = json!(response.headers.get("link"));
        data.content.metadata = Some(metadata);
    }
    data.content.markdown = Some(response.content.clone().into());
    data.access_block = None;
    data.status = response.status.into();
    data.response_headers = Some(response.headers.clone());
    data.response_time_ms = response.response_time_ms;
    if let Some(meta) = data.content.metadata.as_mut() {
        meta["canonical"] = json!(canonical);
        meta["statusCode"] = json!(response.status);
        meta["responseTime"] = json!(response.response_time_ms);
        meta["markdownSource"] = json!("llms_txt");
        meta["llmsTxtSource"] = json!("llmstxt");
        meta["llmsTxtUrl"] = json!(text_url);
    }
}
pub fn direct(requested: &str, text_url: &str, response: &FetchTextResult) -> CrawlData {
    let mut meta = crate::http_crawl::direct_metadata(
        requested,
        response.status.into(),
        response.response_time_ms,
    );
    meta["title"] = json!(crate::http_crawl::title(&response.content));
    meta["canonical"] = json!(requested);
    meta["xRobotsTag"] = json!(response.headers.get("x-robots-tag"));
    meta["linkHeader"] = json!(response.headers.get("link"));
    let mut data = CrawlData {
        content: ContentData {
            metadata: Some(meta),
            ..Default::default()
        },
        raw_html: None,
        access_block: None,
        response_headers: None,
        redirected_url: requested.into(),
        status: response.status.into(),
        response_time_ms: response.response_time_ms,
        fetch_mode: "",
    };
    apply(&mut data, text_url, response);
    data
}

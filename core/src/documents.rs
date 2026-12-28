//! Binary capture policy; conversion belongs to the consuming application.
use crate::{
    content::ContentData,
    contract::{CrawlData, CrawlOptions},
    http::FetchTextResult,
};
pub fn likely_url(url: &str) -> bool {
    crate::download::url_format(url).is_some()
}
pub fn binary_type(kind: Option<&str>) -> bool {
    crate::download::mime_format(kind.unwrap_or("")).is_some()
}
pub fn data(url: &str, response: FetchTextResult, options: &CrawlOptions) -> CrawlData {
    if response.content.is_empty() {
        let mut data = crate::http_crawl::data(
            url,
            crate::access::AccessResponse {
                status: Some(response.status.into()),
                headers: response.headers,
                content_type: response.content_type,
                redirected_url: response.final_url,
                ..Default::default()
            },
            options,
            response.response_time_ms,
        );
        data.fetch_mode = "";
        return data;
    }
    let mut metadata =
        crate::http_crawl::direct_metadata(url, response.status.into(), response.response_time_ms);
    metadata["canonical"] = serde_json::Value::Null;
    metadata["xRobotsTag"] = serde_json::json!(response.headers.get("x-robots-tag"));
    metadata["linkHeader"] = serde_json::json!(response.headers.get("link"));
    CrawlData {
        content: ContentData {
            metadata: Some(metadata),
            file_base64: (!options.formats.is_empty() && !response.content.is_empty())
                .then_some(response.content),
            file_mime_type: Some(
                response
                    .content_type
                    .unwrap_or_else(|| "application/octet-stream".into()),
            ),
            ..Default::default()
        },
        raw_html: None,
        access_block: None,
        response_headers: Some(response.headers),
        redirected_url: response.final_url.unwrap_or_else(|| url.into()),
        status: response.status.into(),
        response_time_ms: response.response_time_ms,
        fetch_mode: "",
    }
}

/// Returns a terminal file/skip capture, or None for an ordinary page.
pub fn capture(
    url: &str,
    response: &FetchTextResult,
    options: &CrawlOptions,
    mode: &'static str,
) -> anyhow::Result<Option<CrawlData>> {
    use base64::Engine;
    if !(200..300).contains(&response.status) {
        return Ok(None);
    }
    let bytes = base64::engine::general_purpose::STANDARD.decode(&response.content)?;
    Ok(capture_body(
        url,
        response,
        &bytes,
        options,
        mode,
        Clone::clone,
    ))
}

pub fn capture_bytes(
    url: &str,
    response: &FetchTextResult<Vec<u8>>,
    options: &CrawlOptions,
) -> Option<CrawlData> {
    use base64::Engine;
    if !(200..300).contains(&response.status) {
        return None;
    }
    capture_body(url, response, &response.content, options, "http", |body| {
        base64::engine::general_purpose::STANDARD.encode(body)
    })
}

fn capture_body<T>(
    url: &str,
    response: &FetchTextResult<T>,
    bytes: &[u8],
    options: &CrawlOptions,
    mode: &'static str,
    encode: impl FnOnce(&T) -> String,
) -> Option<CrawlData> {
    match crate::download::classify(
        response.final_url.as_deref().unwrap_or(url),
        &response.headers,
        bytes,
        true,
    ) {
        crate::download::Decision::File { mime, .. } => {
            let response = FetchTextResult {
                content: encode(&response.content),
                content_type: Some(mime),
                headers: response.headers.clone(),
                status: response.status,
                final_url: response.final_url.clone(),
                response_time_ms: response.response_time_ms,
            };
            let mut data = data(url, response, options);
            if mode == "browser" {
                data.fetch_mode = mode;
            }
            Some(data)
        }
        crate::download::Decision::Skip => Some(CrawlData {
            content: ContentData {
                skip_reason: Some("unsupported_file_type".into()),
                ..Default::default()
            },
            raw_html: None,
            access_block: None,
            response_headers: Some(response.headers.clone()),
            redirected_url: response.final_url.clone().unwrap_or_else(|| url.into()),
            status: response.status.into(),
            response_time_ms: response.response_time_ms,
            fetch_mode: mode,
        }),
        _ => None,
    }
}

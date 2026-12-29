use serde::{Deserialize, Serialize};

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WebCrawlerProxy {
    pub server: String,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct CrawlOptions {
    /// Optional transport policy; the local CLI/MCP always enables one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub network_policy: Option<crate::network::Policy>,
    #[serde(default)]
    pub respect_robots_txt: bool,
    #[serde(default)]
    pub crawl_delay_ms: u64,
    /// Randomized per-domain pacing; defaults match Crawl4AI's dispatcher.
    #[serde(default = "default_pacing_min_ms")]
    pub pacing_min_ms: u64,
    #[serde(default = "default_pacing_max_ms")]
    pub pacing_max_ms: u64,
    #[serde(skip)]
    pub transport_proxy: Option<WebCrawlerProxy>,
    #[serde(skip)]
    pub request_rules: Option<std::sync::Arc<crate::robots::CrawlPolicy>>,
    /// None: automatic fallback; true: always; false: disabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stealth: Option<bool>,
    #[serde(default, rename = "__clientId", skip_serializing)]
    pub client_id: Option<u64>,
    #[serde(default, rename = "__memory", skip_serializing)]
    pub memory: Option<serde_json::Value>,
    #[serde(default, rename = "__repository", skip_serializing)]
    pub repository: Option<serde_json::Value>,
    #[serde(default = "default_formats")]
    pub formats: Vec<Format>,
    #[serde(default)]
    pub proxy: Option<WebCrawlerProxy>,
    #[serde(default)]
    pub headers: std::collections::BTreeMap<String, String>,
    #[serde(default)]
    pub user_agent: Option<String>,
    #[serde(default)]
    pub location: Option<Location>,
    #[serde(default = "default_use_http")]
    pub use_http: bool,
    #[serde(default)]
    pub use_llms_txt: bool,
    #[serde(default)]
    pub http_only: bool,
    #[serde(default)]
    pub defer_challenge_to_proxy: bool,
    #[serde(default = "default_timeout")]
    pub timeout: u64,
    #[serde(default)]
    pub wait_after_load: u64,
    #[serde(default)]
    pub wait_for_selector: Option<String>,
    #[serde(default)]
    pub wait_until: Option<String>,
    #[serde(default)]
    pub wait_for_images: bool,
    #[serde(default)]
    pub remove_consent_popups: bool,
    #[serde(default)]
    pub remove_overlay_elements: bool,
    #[serde(default)]
    pub process_iframes: bool,
    #[serde(default)]
    pub block_ads: bool,
    #[serde(default)]
    pub block_media: bool,
    #[serde(default)]
    pub body_visibility_behavior: Option<String>,
    #[serde(default)]
    pub css_selector: Option<String>,
    #[serde(default)]
    pub use_interactions: bool,
    #[serde(default)]
    pub actions: Vec<CrawlAction>,
    #[serde(default)]
    pub screenshot: Option<ScreenshotType>,
    #[serde(default)]
    pub pdf: bool,
    #[serde(default)]
    pub capture_mhtml: bool,
    #[serde(default)]
    pub capture_network_requests: bool,
    #[serde(default)]
    pub capture_console_messages: bool,
    #[serde(default)]
    pub fetch_ssl_certificate: bool,
    #[serde(default)]
    pub managed_browser: Option<ManagedBrowser>,
    #[serde(default)]
    pub virtual_scroll: Option<VirtualScrollConfig>,
    #[serde(default)]
    pub chunking: Option<crate::chunking::Config>,
    #[serde(default)]
    pub markdown: Option<serde_json::Value>,
    #[serde(default)]
    pub filter: Option<serde_json::Value>,
    #[serde(default)]
    pub user_query: String,
    #[serde(default)]
    pub extraction: Option<crate::extraction::Config>,
    #[serde(default)]
    pub include_tags: Vec<String>,
    #[serde(default)]
    pub exclude_tags: Vec<String>,
}

fn default_pacing_min_ms() -> u64 {
    100
}
fn default_pacing_max_ms() -> u64 {
    400
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Location {
    pub country: Option<String>,
    pub languages: Option<Vec<String>>,
    pub timezone: Option<String>,
}
impl Location {
    pub fn accept_language(&self) -> Option<String> {
        self.languages.as_ref().map(|languages| {
            if languages.is_empty() {
                return "en-US,en;q=0.9".into();
            }
            languages
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    if i == 0 {
                        s.clone()
                    } else {
                        format!("{s};q={:.1}", (1.0 - i as f64 * 0.1).max(0.1))
                    }
                })
                .collect::<Vec<_>>()
                .join(",")
        })
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VirtualScrollConfig {
    pub container_selector: String,
    #[serde(default)]
    pub scroll_count: Option<f64>,
    #[serde(default)]
    pub scroll_by: Option<serde_json::Value>,
    #[serde(default)]
    pub wait_after_scroll: Option<f64>,
}

fn default_use_http() -> bool {
    true
}

fn default_formats() -> Vec<Format> {
    vec![Format::Markdown, Format::CleanHtml]
}

fn default_timeout() -> u64 {
    30_000
}

#[derive(Clone, Deserialize, Serialize, PartialEq, Eq)]
pub enum Format {
    #[serde(rename = "rawHtml")]
    RawHtml,
    #[serde(rename = "cleanHtml")]
    CleanHtml,
    #[serde(rename = "markdown")]
    Markdown,
    #[serde(rename = "links")]
    Links,
    #[serde(rename = "text")]
    Text,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FormatContent {
    pub content: String,
    pub word_count: usize,
    pub content_length: usize,
}

// Count word starts in ASCII runs with adjacent-byte comparisons. For
// Unicode blocks, count UTF-16 units and the reference whitespace in one pass.
fn format_lengths(content: &str) -> (usize, usize) {
    fn ascii_space(b: u8) -> bool {
        b == b' ' || (9..=13).contains(&b)
    }
    let mut previous_space = true;
    let mut words = 0;
    let mut units = 0;
    let mut rest = content;
    while !rest.is_empty() {
        let size = rest.len().min(128);
        let chunk = &rest.as_bytes()[..size];
        if chunk.is_ascii() {
            words += usize::from(previous_space && !ascii_space(chunk[0]));
            words += chunk
                .iter()
                .zip(&chunk[1..])
                .map(|(&a, &b)| usize::from(ascii_space(a) & !ascii_space(b)))
                .sum::<usize>();
            previous_space = ascii_space(chunk[size - 1]);
            units += size;
            rest = &rest[size..];
        } else {
            let end = rest.floor_char_boundary(size);
            for c in rest[..end].chars() {
                let space = crate::content::space(c);
                words += usize::from(previous_space && !space);
                units += c.len_utf16();
                previous_space = space;
            }
            rest = &rest[end..];
        }
    }
    (words, units)
}

impl From<String> for FormatContent {
    fn from(content: String) -> Self {
        // JavaScript measures strings in UTF-16 units and its whitespace set
        // includes the BOM but excludes the Unicode next-line character.
        let (word_count, content_length) = format_lengths(&content);
        Self {
            content,
            word_count,
            content_length,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrawlData {
    #[serde(flatten)]
    pub content: crate::content::ContentData,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw_html: Option<FormatContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_block: Option<crate::access::AccessBlock>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response_headers: Option<std::collections::BTreeMap<String, String>>,
    pub redirected_url: String,
    pub status: i64,
    pub response_time_ms: u64,
    #[serde(skip_serializing_if = "str::is_empty")]
    pub fetch_mode: &'static str,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrawlError {
    pub message: String,
    pub code: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status_code: Option<i64>,
}

#[derive(Debug)]
pub struct CrawlResult {
    pub url: String,
    pub success: bool,
    pub data: Option<CrawlData>,
    pub error: Option<CrawlError>,
    data_override: Option<serde_json::Value>,
}

impl Serialize for CrawlResult {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("url", &self.url)?;
        map.serialize_entry("success", &self.success)?;
        if let Some(data) = &self.data_override {
            map.serialize_entry("data", data)?;
        } else {
            map.serialize_entry("data", &self.data)?;
        }
        if let Some(error) = &self.error {
            map.serialize_entry("error", error)?;
        }
        map.end()
    }
}
impl CrawlResult {
    pub fn skipped_archive(url: String) -> Self {
        Self {
            url,
            success: true,
            data: None,
            error: None,
            data_override: Some(
                serde_json::json!({"skipReason":"unsupported_archive","status":null}),
            ),
        }
    }
    pub fn llms_rate_limited(
        url: String,
        headers: std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self {
            url,
            success: false,
            data: None,
            error: Some(CrawlError {
                message: "Blocked by access protection: status:429".into(),
                code: "CRAWL_BLOCKED",
                status_code: Some(429),
            }),
            data_override: Some(
                serde_json::json!({"status":429,"responseHeaders":headers,"accessBlock":{"isBlocked":true,"provider":"unknown","reason":"status_code","statusCode":429,"matchedSignals":["status:429"]}}),
            ),
        }
    }
    pub fn from_response(url: &str, response: Result<CrawlData, String>) -> Self {
        let (data, error) = match response {
            Ok(mut data) => {
                let status = data.status;
                if let Some(reason) = data.content.skip_reason.take() {
                    return Self {
                        url: url.into(),
                        success: true,
                        data: None,
                        error: None,
                        data_override: Some(
                            serde_json::json!({"skipReason":reason,"status":status,"responseHeaders":data.response_headers,"redirectedUrl":data.redirected_url,"fetchMode":data.fetch_mode}),
                        ),
                    };
                }
                // Ordinary HTTP failures expose the status without the page body.
                // Access blocks also retain diagnostics for retry decisions.
                let blocked = data.access_block.as_ref().filter(|block| block.is_blocked);
                if status >= 400 || blocked.is_some() {
                    data.raw_html = None;
                    let metadata = data.content.metadata.take();
                    data.content = crate::content::ContentData {
                        metadata,
                        ..Default::default()
                    };
                }
                let error = if let Some(block) = blocked {
                    Some(CrawlError {
                        message: format!(
                            "Blocked by access protection: {}",
                            block.matched_signals.join(", ")
                        ),
                        code: "CRAWL_BLOCKED",
                        status_code: block.status_code,
                    })
                } else {
                    (status >= 400).then(|| CrawlError {
                        message: format!("Failed to fetch page: HTTP {status}"),
                        code: "CRAWL_ERROR",
                        status_code: Some(status),
                    })
                };
                let discard = status >= 400 && blocked.is_none();
                (if discard { None } else { Some(data) }, error)
            }
            Err(message) => (
                None,
                Some(CrawlError {
                    code: "CRAWL_ERROR",
                    message,
                    status_code: None,
                }),
            ),
        };
        Self {
            url: url.into(),
            success: error.is_none(),
            data_override: None,
            data,
            error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn blocked_results_take_precedence_over_http_status_and_hide_content() {
        for status in [200, 403, 429] {
            let response = crate::access::AccessResponse {
                status: Some(status),
                content: "<html>Checking your browser</html>".into(),
                ..Default::default()
            };
            let block = crate::access::detect_access_block(&response, Some("https://example.com"));
            let signals = block.as_ref().unwrap().matched_signals.join(", ");
            let result = CrawlResult::from_response(
                "https://example.com",
                Ok(CrawlData {
                    content: Default::default(),
                    raw_html: Some(response.content.into()),
                    access_block: block,
                    response_headers: Some(std::collections::BTreeMap::from([(
                        "retry-after".into(),
                        "30".into(),
                    )])),
                    redirected_url: "https://example.com/".into(),
                    status,
                    response_time_ms: 5,
                    fetch_mode: "browser",
                }),
            );
            let value = serde_json::to_value(result).unwrap();
            assert_eq!(value["success"], false);
            assert_eq!(value["error"]["code"], "CRAWL_BLOCKED");
            assert_eq!(value["error"]["statusCode"], status);
            assert_eq!(
                value["error"]["message"],
                format!("Blocked by access protection: {signals}")
            );
            assert!(value["data"].get("rawHtml").is_none());
            assert_eq!(value["data"]["responseHeaders"]["retry-after"], "30");
            assert_eq!(value["data"]["accessBlock"]["isBlocked"], true);
        }
    }
    #[test]
    fn uses_javascript_string_metrics() {
        let value = FormatContent::from("a😀\u{feff}b\u{0085}c".to_owned());
        assert_eq!((value.content_length, value.word_count), (7, 2));
    }

    #[test]
    fn unsupported_options_are_reported() {
        for input in [
            r#"{"formats":["unknown"]}"#,
            r#"{"formats":["rawHtml"],"unknownOption":true}"#,
        ] {
            assert!(serde_json::from_str::<CrawlOptions>(input).is_err());
        }
    }

    #[test]
    fn public_http_errors_keep_status_without_page_data() {
        let data = CrawlData {
            content: Default::default(),
            status: 404,
            raw_html: Some("missing".to_owned().into()),
            access_block: None,
            response_headers: None,
            fetch_mode: "browser",
            redirected_url: "https://example.org/".into(),
            response_time_ms: 10,
        };
        let result = CrawlResult::from_response("https://example.org/", Ok(data));
        let value = serde_json::to_value(result).unwrap();
        assert_eq!(value["success"], false);
        assert!(value["data"].get("rawHtml").is_none());
        assert_eq!(value["data"], serde_json::Value::Null);
        assert_eq!(value["error"]["code"], "CRAWL_ERROR");
        assert_eq!(value["error"]["statusCode"], 404);
    }

    #[test]
    fn failures_without_an_http_response_omit_status() {
        let result = CrawlResult::from_response("https://example.org/", Err("timeout".into()));
        let value = serde_json::to_value(result).unwrap();
        assert_eq!(value["success"], false);
        assert!(value["data"].is_null());
        assert!(value["error"].get("statusCode").is_none());
    }

    #[test]
    fn status_only_options_preserve_the_empty_format_list() {
        let options: CrawlOptions = serde_json::from_str(r#"{"formats":[]}"#).unwrap();
        assert!(options.formats.is_empty());
        assert_eq!(options.timeout, 30_000);
        assert_eq!(options.wait_after_load, 0);
    }

    #[test]
    fn error_content_is_omitted_for_all_reference_error_statuses() {
        let fixtures: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/http-error-contract.json")).unwrap();
        for fixture in fixtures {
            let status = fixture["status"].as_i64().unwrap();
            let result = CrawlResult::from_response(
                fixture["expected"]["url"].as_str().unwrap(),
                Ok(CrawlData {
                    content: Default::default(),
                    status,
                    raw_html: Some("error page".to_owned().into()),
                    access_block: None,
                    response_headers: None,
                    fetch_mode: "browser",
                    redirected_url: "https://example.org/final".into(),
                    response_time_ms: 10,
                }),
            );
            let value = serde_json::to_value(result).unwrap();
            assert_eq!(value, fixture["expected"]);
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CrawlAction {
    #[serde(rename = "type")]
    pub kind: String,
    pub selector: Option<String>,
    pub text: Option<String>,
    pub key: Option<String>,
    pub expression: Option<String>,
    pub milliseconds: Option<f64>,
    pub x: Option<f64>,
    pub y: Option<f64>,
}

#[derive(Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum ScreenshotType {
    Screenshot,
    FullPageScreenshot,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Screenshot {
    pub data: String,
    pub format: String,
    pub width: u64,
    pub height: u64,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ManagedBrowser {
    pub enabled: bool,
    pub user_data_dir: Option<String>,
    pub debugging_port: Option<u16>,
    pub cdp_url: Option<String>,
    pub headless: Option<bool>,
    pub host: Option<String>,
    pub extra_args: Vec<String>,
}

#[cfg(test)]
#[test]
fn format_counts_preserve_utf16_and_word_boundaries() {
    for size in 0..260 {
        for suffix in [
            "",
            "\u{85}",
            "\u{b}abc \u{feff} d",
            "日本語💡 \r\nabc\tend ",
            "\u{a0} spaced \u{2002}界",
        ] {
            let s = format!("{}{suffix}{}", "a ".repeat(size / 2), "x".repeat(size % 2));
            assert_eq!(
                format_lengths(&s),
                (
                    s.split(crate::content::space)
                        .filter(|s| !s.is_empty())
                        .count(),
                    s.encode_utf16().count()
                )
            );
        }
    }
}

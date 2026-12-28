//! Access-protection signals, ported from the reference accessBlockDetector.
use regex::bytes::Regex;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::LazyLock};
use url::Url;

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AccessResponse {
    pub content: String,
    pub status: Option<i64>,
    pub headers: BTreeMap<String, String>,
    pub content_type: Option<String>,
    pub file_base64: Option<String>,
    pub redirected_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AccessBlock {
    pub is_blocked: bool,
    pub provider: String,
    pub reason: String,
    #[serde(default)]
    pub status_code: Option<i64>,
    pub matched_signals: Vec<String>,
}

// ECMAScript non-Unicode regexes use ASCII word/digit classes and a distinct
// whitespace set. Fold ASCII in the compiled patterns so each scan can
// borrow the response bytes. Unicode mode is local to whitespace classes.
fn pattern(source: &str) -> Regex {
    const WS: &str = r"\x09-\x0d\x20\u{a0}\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}\u{feff}";
    regex::bytes::RegexBuilder::new(
        &source
            .replace(r"[\s\S]", "(?s:.)")
            .replace(r"\S", &format!("(?u:[^{WS}])"))
            .replace(r"\s", &format!("(?u:[{WS}])"))
            .replace(r"\b", r"(?-u:\b)")
            .replace(r"\d", "[0-9]"),
    )
    .unicode(false)
    .case_insensitive(true)
    .build()
    .expect("fixed reference regex")
}

type Marker = (Regex, &'static str, bool);
static MARKERS: LazyLock<Vec<Marker>> = LazyLock::new(|| {
    vec![
        (
            pattern(r"we're verifying your browser|vercel\.link/security-checkpoint"),
            "vercel_challenge_page",
            false,
        ),
        (
            pattern(r#"<(?:iframe|script)\b[^>]*\bsrc\s*=\s*["'][^"']*captcha-delivery\.com\b"#),
            "datadome_captcha",
            false,
        ),
        (
            pattern(
                r"challenge-form[\s\S]*?__cf_chl_f_tk=|/cdn-cgi/challenge-platform/\S*orchestrate",
            ),
            "cloudflare_challenge",
            false,
        ),
        (
            pattern(
                r#"<script\b[^>]*\bsrc\s*=\s*["'](?:https?:)?//(?:challenges\.cloudflare\.com/turnstile/|(?:www\.)?(?:google\.com|recaptcha\.net)/recaptcha/|(?:js\.)?hcaptcha\.com/)"#,
            ),
            "captcha_verification_redirect",
            true,
        ),
        (
            pattern(r#"class=["'](?:cf-turnstile|g-recaptcha|h-captcha)["']"#),
            "captcha",
            true,
        ),
        (
            pattern(r"window\._pxappid\s*=|captcha\.px-cdn\.net"),
            "perimeterx_challenge",
            false,
        ),
        (
            pattern(r"_incapsula_resource|incapsula\s+incident\s+id"),
            "imperva_challenge",
            false,
        ),
        (
            pattern(r"reference\s*#\s*\d+\.[0-9a-f]+\.\d+\.[0-9a-f]+"),
            "akamai_challenge",
            false,
        ),
        (
            pattern(r"kpsdk\.scriptstart\s*=\s*kpsdk\.now\(\)"),
            "kasada_challenge",
            false,
        ),
    ]
});
static SHORT_MARKERS: LazyLock<Vec<Marker>> = LazyLock::new(|| {
    vec![
        (
            pattern(r"please\s+enable\s+js\s+and\s+disable\s+any\s+ad\s+blocker"),
            "datadome_js_check",
            false,
        ),
        (
            pattern(r"checking\s+your\s+browser|<title>\s*just\s+a\s+moment"),
            "browser_check",
            false,
        ),
        (
            pattern(
                r"access\s+denied|pardon\s+our\s+interruption|blocked\s+by\s+(?:network\s+)?security",
            ),
            "access_denied",
            false,
        ),
        (
            pattern(
                r"sucuri\s+website\s+firewall|access\s+to\s+this\s+page\s+has\s+been\s+blocked",
            ),
            "security_checkpoint",
            false,
        ),
    ]
});
static HTML: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"^\s*(?:<!doctype\s+html|<html\b|<body\b)"));

fn verification_redirect(redirected: Option<&str>, requested: Option<&str>) -> bool {
    let (Some(redirected), Some(requested)) = (redirected, requested) else {
        return false;
    };
    let (Ok(mut redirected), Ok(mut requested)) = (Url::parse(redirected), Url::parse(requested))
    else {
        return false;
    };
    redirected.set_fragment(None);
    requested.set_fragment(None);
    if redirected == requested {
        return false;
    }
    let path = redirected.path().to_ascii_lowercase();
    let path = path.strip_suffix('/').unwrap_or(&path);
    if !matches!(
        path,
        "/clearance" | "/challenge" | "/captcha" | "/verify" | "/verification"
    ) {
        return false;
    }
    for (key, value) in redirected.query_pairs() {
        if value.is_empty()
            || !matches!(
                key.to_ascii_lowercase().as_str(),
                "returnurl" | "return_url" | "redirecturl" | "redirect_url" | "next"
            )
        {
            continue;
        }
        // A malformed eligible destination aborts the reference's entire check.
        let Ok(mut destination) = redirected.join(&value) else {
            return false;
        };
        destination.set_fragment(None);
        if destination == requested {
            return true;
        }
    }
    false
}

pub fn detect_access_block(
    response: &AccessResponse,
    requested_url: Option<&str>,
) -> Option<AccessBlock> {
    if response.file_base64.as_ref().is_some_and(|s| !s.is_empty()) {
        return None;
    }
    let headers: BTreeMap<_, _> = response
        .headers
        .iter()
        .map(|(k, v)| (k.to_ascii_lowercase(), v.as_str()))
        .collect();
    let content_type = response
        .content_type
        .as_deref()
        .or_else(|| headers.get("content-type").copied())
        .unwrap_or("")
        .to_ascii_lowercase();
    let content = response.content.as_bytes();
    let is_html = content_type.contains("text/html")
        || content_type.contains("application/xhtml+xml")
        || HTML.is_match(content);
    let blocked_status = matches!(response.status, Some(401 | 403 | 429))
        || (response.status == Some(503) && is_html);
    let mut signals = Vec::new();
    if blocked_status {
        signals.push(format!("status:{}", response.status.unwrap()));
    }
    if is_html {
        let redirected = verification_redirect(response.redirected_url.as_deref(), requested_url);
        for (regex, signal, requires_redirect) in MARKERS.iter() {
            if (!requires_redirect || redirected) && regex.is_match(content) {
                signals.push((*signal).into());
            }
        }
        // Each UTF-16 unit takes one to three UTF-8 bytes. Only the
        // ambiguous middle range needs a character count.
        if content.len() < 10_000
            || content.len() < 30_000
                && response.content.encode_utf16().take(10_000).count() < 10_000
        {
            for (regex, signal, _) in SHORT_MARKERS.iter() {
                if regex.is_match(content) {
                    signals.push((*signal).into());
                }
            }
        }
    }
    if signals.is_empty() {
        return None;
    }
    let challenge = signals.iter().any(|s| !s.starts_with("status:"));
    let vercel_id = headers.get("x-vercel-id").is_some_and(|s| !s.is_empty());
    let vercel_cache = headers.get("x-vercel-cache").is_some_and(|s| !s.is_empty());
    let vercel_server = headers
        .get("server")
        .is_some_and(|s| s.to_ascii_lowercase().contains("vercel"));
    let vercel = vercel_id
        || vercel_cache
        || vercel_server
        || signals.iter().any(|s| s == "vercel_challenge_page");
    if vercel_id {
        signals.push("x-vercel-id".into());
    }
    if vercel_cache {
        signals.push("x-vercel-cache".into());
    }
    if vercel_server {
        signals.push("server:vercel".into());
    }
    Some(AccessBlock {
        is_blocked: true,
        provider: if vercel { "vercel" } else { "unknown" }.into(),
        reason: if blocked_status && challenge {
            "status_and_challenge"
        } else if blocked_status {
            "status_code"
        } else {
            "challenge_page"
        }
        .into(),
        status_code: response.status,
        matched_signals: signals,
    })
}

pub fn is_browser_challenge(block: Option<&AccessBlock>) -> bool {
    block.is_some_and(|block| {
        block.is_blocked
            && block.status_code != Some(429)
            && block.matched_signals.iter().any(|signal| {
                MARKERS
                    .iter()
                    .chain(SHORT_MARKERS.iter())
                    .any(|(_, marker, _)| *marker != "access_denied" && *marker == signal)
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn case_insensitive_markers_keep_ascii_case_and_utf16_limits() {
        let blocked = |text: String| {
            detect_access_block(
                &AccessResponse {
                    content_type: Some("text/html".into()),
                    content: text,
                    ..Default::default()
                },
                None,
            )
            .is_some()
        };
        let phrase = "ACCESS\u{a0}DENIED";
        assert!(blocked(format!(
            "{phrase}{}",
            "界".repeat(9999 - phrase.encode_utf16().count())
        )));
        assert!(!blocked(format!(
            "{phrase}{}",
            "界".repeat(10000 - phrase.encode_utf16().count())
        )));
        assert!(!blocked("ACCEſS DENIED".into()));
        assert!(blocked(format!(
            "{}KPSDK.ScriptStart = kpsdk.now()",
            "界".repeat(11000)
        )));
    }

    #[test]
    fn matches_typescript_detection_and_routing() {
        let cases: Vec<serde_json::Value> =
            serde_json::from_str(include_str!("../../tests/access-contract.json")).unwrap();
        for case in cases {
            let response: AccessResponse =
                serde_json::from_value(case["response"].clone()).unwrap();
            let block = detect_access_block(&response, case["requestedUrl"].as_str());
            assert_eq!(
                serde_json::to_value(&block).unwrap(),
                case["expected"],
                "{}",
                case["name"]
            );
            assert_eq!(
                is_browser_challenge(block.as_ref()),
                case["challenge"].as_bool().unwrap(),
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn arbitrary_signals_do_not_trigger_proxy_routing() {
        for status in [None, Some(200), Some(403), Some(429)] {
            for signal in ["status:403", "access_denied", "captcha", "unrecognized"] {
                for blocked in [false, true] {
                    let block = AccessBlock {
                        is_blocked: blocked,
                        provider: "unknown".into(),
                        reason: "status_code".into(),
                        status_code: status,
                        matched_signals: vec![signal.into()],
                    };
                    assert_eq!(
                        is_browser_challenge(Some(&block)),
                        blocked && status != Some(429) && signal == "captcha"
                    );
                }
            }
        }
        assert!(!is_browser_challenge(None));
    }
}

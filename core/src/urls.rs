use percent_encoding::percent_decode_str;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use url::{Position, Url, form_urlencoded};

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct NormalizeOptions {
    pub base: Option<String>,
    pub drop_hash: Option<bool>,
    pub lowercase_host: Option<bool>,
    pub strip_trailing_slash: Option<bool>,
    pub tracking_params: Option<Vec<String>>,
    pub tracking_param_prefixes: Option<Vec<String>>,
}

fn parse(input: &str, base: Option<&str>) -> Option<Url> {
    match base.filter(|base| !base.is_empty()) {
        Some(base) => Url::parse(base).ok()?.join(input).ok(),
        None => Url::parse(input).ok(),
    }
}

fn canonicalize(mut url: Url, drop_hash: bool, lowercase_host: bool, strip_slash: bool) -> Url {
    if drop_hash {
        url.set_fragment(None);
    }
    if lowercase_host
        && let Some(host) = url.host_str()
        && host.bytes().any(|b| b.is_ascii_uppercase())
    {
        let lower = host.to_ascii_lowercase();
        let _ = url.set_host(Some(&lower));
    }
    if strip_slash
        && !url.cannot_be_a_base()
        && url.path().len() > 1
        && let Some(path) = url.path().strip_suffix('/')
    {
        let path = path.to_owned();
        url.set_path(&path);
    }
    url
}

pub fn normalize_url(input: &str, opts: &NormalizeOptions) -> Option<String> {
    Some(normalize_parsed(parse(input, opts.base.as_deref())?, opts).into())
}

pub(crate) fn normalize_parsed(parsed: Url, opts: &NormalizeOptions) -> Url {
    const DEFAULT_PARAMS: &[&str] = &[
        "utm_source",
        "utm_medium",
        "utm_campaign",
        "utm_term",
        "utm_content",
        "ref",
        "fbclid",
        "gclid",
    ];
    let mut url = canonicalize(
        parsed,
        opts.drop_hash.unwrap_or(true),
        opts.lowercase_host.unwrap_or(true),
        opts.strip_trailing_slash.unwrap_or(true),
    );
    if url.query().is_none() {
        return url;
    }
    if opts.tracking_params.as_ref().is_none_or(|v| !v.is_empty())
        || opts
            .tracking_param_prefixes
            .as_ref()
            .is_none_or(|v| !v.is_empty())
    {
        let mut query = form_urlencoded::Serializer::new(String::new());
        for (key, value) in url.query_pairs() {
            let exact = opts.tracking_params.as_ref().map_or_else(
                || DEFAULT_PARAMS.contains(&key.as_ref()),
                |params| params.iter().any(|p| p == &*key),
            );
            let prefix = opts.tracking_param_prefixes.as_ref().map_or_else(
                || key.starts_with("utm_"),
                |prefixes| prefixes.iter().any(|p| key.starts_with(p)),
            );
            if !exact && !prefix {
                query.append_pair(&key, &value);
            }
        }
        let query = query.finish();
        url.set_query((!query.is_empty()).then_some(&query));
    }
    url
}

pub fn normalize_identity_url(input: &str, base: Option<&str>) -> Option<String> {
    let url = canonicalize(parse(input, base)?, true, true, true);
    let path = url.path();
    let file_like = path
        .rsplit('/')
        .find(|s| !s.is_empty())
        .and_then(|s| s.rsplit_once('.'))
        .is_some_and(|(_, ext)| {
            (1..=10).contains(&ext.len()) && ext.bytes().all(|b| b.is_ascii_alphanumeric())
        });
    let mut result = format!(
        "{}://{}",
        url.scheme(),
        &url[Position::BeforeHost..Position::AfterPort]
    );
    if path != "/" {
        if file_like {
            result.push_str(path);
        } else {
            result.push_str(&path.to_lowercase());
        }
    }
    if let Some(q) = url.query().filter(|q| !q.is_empty()) {
        result.push('?');
        result.push_str(q);
    }
    Some(result)
}

pub fn get_queryless_url(input: &str) -> Option<String> {
    let mut url = canonicalize(parse(input, None)?, true, true, true);
    url.query().filter(|q| !q.is_empty())?;
    url.set_query(None);
    Some(url.into())
}

pub(crate) fn decode_component(value: &str) -> Option<std::borrow::Cow<'_, str>> {
    let bytes = value.as_bytes();
    if bytes.iter().enumerate().any(|(i, b)| {
        *b == b'%'
            && !bytes
                .get(i + 1..i + 3)
                .is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
    }) {
        return None;
    }
    percent_decode_str(value).decode_utf8().ok()
}

pub fn is_crawlable_content_url(input: &str, base: Option<&str>) -> bool {
    let Some(url) = parse(input, base) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let mut filename = "";
    for segment in url.path().split('/').filter(|s| !s.is_empty()) {
        let Some(decoded) = decode_component(segment) else {
            return false;
        };
        if decoded.len() >= 3 && decoded.bytes().all(|b| b == b'.') {
            return false;
        }
        filename = segment;
    }
    let filename = filename.to_ascii_lowercase();
    !(filename == "graph.json"
        || filename == "llms.txt"
        || filename
            .strip_prefix("llms-")
            .and_then(|s| s.strip_suffix(".txt"))
            .is_some_and(|s| {
                !s.is_empty()
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
            }))
}

pub fn generate_content_hash(content: &str) -> String {
    format!("{:x}", Sha256::digest(content.as_bytes()))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeOptions {
    pub url: String,
    pub root_url: String,
    #[serde(default)]
    pub include_external: bool,
    #[serde(default)]
    pub include_paths: Vec<String>,
    #[serde(default)]
    pub exclude_paths: Vec<String>,
}

fn clean_filter(filter: &str) -> &str {
    let filter = filter.trim();
    for quote in ['\'', '"'] {
        if let Some(inner) = filter
            .strip_prefix(quote)
            .and_then(|s| s.strip_suffix(quote))
        {
            return inner.trim();
        }
    }
    filter
}

// URLs are serialized before matching. The reference glob uses JS regular
// expressions without the Unicode flag, so '?' consumes one UTF-16 unit.
fn glob_matches(pattern: &str, value: &str) -> bool {
    let pattern: Vec<_> = pattern.encode_utf16().collect();
    let value: Vec<_> = value.encode_utf16().collect();
    let (mut p, mut v) = (0, 0);
    let mut resume = None;
    while v < value.len() {
        match pattern.get(p).copied() {
            Some(42) => {
                p += 1;
                resume = Some((p, v));
            }
            Some(unit) if unit == 63 || unit == value[v] => {
                p += 1;
                v += 1;
            }
            _ => match resume {
                Some((after_star, previous)) => {
                    v = previous + 1;
                    p = after_star;
                    resume = Some((p, v));
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|&unit| unit == 42)
}

fn matches_filter(url: &Url, filter: &str) -> bool {
    let filter = clean_filter(filter);
    if !filter.starts_with('/') {
        return glob_matches(filter, url.as_str());
    }
    if filter.contains(['*', '?']) {
        return glob_matches(filter, url.path());
    }
    let path = filter.trim_end_matches('/');
    path.is_empty()
        || url.path() == path
        || url
            .path()
            .strip_prefix(path)
            .is_some_and(|s| s.starts_with('/'))
}

pub(crate) fn matches_paths(url: &Url, includes: &[String], excludes: &[String]) -> bool {
    let mut includes = includes
        .iter()
        .map(|s| clean_filter(s))
        .filter(|s| !s.is_empty())
        .peekable();
    (includes.peek().is_none() || includes.any(|s| matches_filter(url, s)))
        && !excludes
            .iter()
            .map(|s| clean_filter(s))
            .filter(|s| !s.is_empty())
            .any(|s| matches_filter(url, s))
}

pub fn matches_url_path_filters(input: &str, includes: &[String], excludes: &[String]) -> bool {
    Url::parse(input).is_ok_and(|url| matches_paths(&url, includes, excludes))
}

pub fn is_url_within_crawl_scope(opts: &ScopeOptions) -> bool {
    let (Ok(url), Ok(root)) = (Url::parse(&opts.url), Url::parse(&opts.root_url)) else {
        return false;
    };
    fn host_port(url: &Url) -> &str {
        let host = &url[Position::BeforeHost..Position::AfterPort];
        host.strip_prefix("www.").unwrap_or(host)
    }
    matches!(url.scheme(), "http" | "https")
        && (opts.include_external || host_port(&url) == host_port(&root))
        && matches_paths(&url, &opts.include_paths, &opts.exclude_paths)
}

/// Match the public archive policy before worker admission or network access.
pub fn is_zip_url(input: &str) -> bool {
    url::Url::parse(input)
        .ok()
        .and_then(|url| decode_component(url.path()).map(|s| s.to_ascii_lowercase()))
        .is_some_and(|path| path.ends_with(".zip"))
}

/// Archive response policy, including RFC 5987 disposition filenames.
pub fn is_zip_response(url: &str, headers: &std::collections::BTreeMap<String, String>) -> bool {
    static FILENAME: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r#"(?i)(?:^|;)\s*filename\*?\s*=\s*(?:"([^"]*)"|([^;]*))"#).unwrap()
    });
    let header = |key: &str| {
        headers
            .iter()
            .find(|(name, _)| name.eq_ignore_ascii_case(key))
            .map(|(_, v)| v.as_str())
            .unwrap_or("")
    };
    for cap in FILENAME.captures_iter(header("content-disposition")) {
        let raw = cap
            .get(1)
            .or_else(|| cap.get(2))
            .map(|v| v.as_str().trim())
            .unwrap_or("");
        if decode_component(raw)
            .unwrap_or_else(|| raw.into())
            .to_ascii_lowercase()
            .ends_with(".zip")
        {
            return true;
        }
    }
    is_zip_url(url)
        || [
            "application/zip",
            "application/x-zip",
            "application/x-zip-compressed",
        ]
        .contains(
            &header("content-type")
                .split(';')
                .next()
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase()
                .as_str(),
        )
}

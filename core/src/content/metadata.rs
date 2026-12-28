use super::{Node, document_base, nonempty, space, trim};
use serde_json::{Value, json};
use std::collections::HashMap;
use url::Url;

pub fn metadata(root: &Node, requested: &str) -> Value {
    with_base(root, requested, document_base(root, requested).as_ref())
}

pub(super) fn with_base(root: &Node, requested: &str, base: Option<&Url>) -> Value {
    // Keep arbitrary rel=author elements, but skip ordinary body elements
    // in the repeated metadata lookups.
    fn collect<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
        if n.node_type == 1
            && (matches!(
                n.name.as_str(),
                "html" | "title" | "meta" | "time" | "script" | "link"
            ) || super::heading(&n.name)
                || n.attr("rel") == Some("author"))
        {
            out.push(n);
        }
        for child in &n.children {
            if child.node_type != 3 {
                collect(child, out);
            }
        }
    }
    let mut nodes = Vec::new();
    collect(root, &mut nodes);
    let attr = |tag: &str, key: &str, val: &str, field: &str| -> Option<String> {
        nodes
            .iter()
            .find(|n| (tag.is_empty() || n.name == tag) && n.attr(key) == Some(val))
            .and_then(|n| nonempty(n.attr(field)))
            .map(str::to_owned)
    };
    let meta = |key: &str, val: &str| attr("meta", key, val, "content");
    let mut data = Value::Object(serde_json::Map::with_capacity(64));
    data["url"] = requested.into();
    data["statusCode"] = Value::Null;
    data["responseTime"] = Value::Null;
    data["metaTags"] = json!(
        nodes
            .iter()
            .filter(|n| n.name == "meta")
            .filter_map(|n| {
                let name = trim(n.attr("name")?).to_lowercase();
                if name.is_empty() {
                    return None;
                }
                Some(json!({"name":name,"content":n.attr("content")?}))
            })
            .collect::<Vec<_>>()
    );
    data["headings"] = json!(nodes.iter().filter(|n| matches!(n.name.as_str(), "h1"|"h2"|"h3"|"h4"|"h5"|"h6")).map(|n| {
        json!({"level":n.name.as_bytes()[1]-b'0',"text":n.text().split(space).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ")})
    }).collect::<Vec<_>>());
    data["title"] = json!(
        nodes
            .iter()
            .find(|n| n.name == "title")
            .map(|n| trim(&n.text()).to_owned())
            .filter(|s| !s.is_empty())
    );
    for name in ["description", "keywords", "robots"] {
        data[name] = json!(meta("name", name));
    }
    let authors: String = nodes
        .iter()
        .filter(|n| n.attr("rel") == Some("author"))
        .map(|n| n.text())
        .collect();
    data["author"] = json!(
        meta("name", "author")
            .or_else(|| meta("property", "article:author"))
            .or_else(|| nonempty(Some(trim(&authors))).map(str::to_owned))
    );
    data["publishedDate"] = json!(
        meta("property", "article:published_time")
            .or_else(|| meta("name", "date"))
            .or_else(|| nodes
                .iter()
                .find(|n| n.name == "time" && n.attr("datetime").is_some())
                .and_then(|n| nonempty(n.attr("datetime")))
                .map(str::to_owned))
    );
    data["lastModified"] =
        json!(meta("property", "article:modified_time").or_else(|| meta("name", "last-modified")));
    data["language"] = json!(
        nodes
            .iter()
            .find(|n| n.name == "html")
            .and_then(|n| nonempty(n.attr("lang")))
            .map(str::to_owned)
            .or_else(|| meta("http-equiv", "content-language"))
            .or_else(|| meta("name", "language"))
    );
    data["canonical"] = json!(attr("link", "rel", "canonical", "href"));
    for (field, key) in [
        ("ogTitle", "title"),
        ("ogDescription", "description"),
        ("ogUrl", "url"),
        ("ogImage", "image"),
        ("ogSiteName", "site_name"),
        ("ogLocale", "locale"),
        ("ogAudio", "audio"),
        ("ogVideo", "video"),
        ("ogDeterminer", "determiner"),
    ] {
        data[field] = json!(meta("property", &format!("og:{key}")));
    }
    data["ogLocaleAlternate"] = json!(
        nodes
            .iter()
            .filter(|n| n.name == "meta" && n.attr("property") == Some("og:locale:alternate"))
            .filter_map(|n| nonempty(n.attr("content")))
            .collect::<Vec<_>>()
    );
    data["articleTag"] = json!(meta("name", "article:tag"));
    data["articleSection"] = json!(meta("name", "article:section"));
    let mut twitter = HashMap::new();
    for n in nodes.iter().filter(|n| n.name == "meta") {
        if let Some(content) = n.attr("content") {
            for field in ["name", "property"] {
                if let Some(key) = n.attr(field) {
                    let key = trim(key).to_lowercase();
                    if key.starts_with("twitter:") {
                        twitter.entry(key).or_insert(content);
                    }
                }
            }
        }
    }
    for (field, key) in [
        ("twitterCard", "twitter:card"),
        ("twitterTitle", "twitter:title"),
        ("twitterDescription", "twitter:description"),
        ("twitterImage", "twitter:image"),
        ("twitterImageAlt", "twitter:image:alt"),
        ("twitterSite", "twitter:site"),
        ("twitterSiteId", "twitter:site:id"),
        ("twitterCreator", "twitter:creator"),
        ("twitterCreatorId", "twitter:creator:id"),
        ("twitterPlayer", "twitter:player"),
        ("twitterPlayerWidth", "twitter:player:width"),
        ("twitterPlayerHeight", "twitter:player:height"),
        ("twitterPlayerStream", "twitter:player:stream"),
        (
            "twitterPlayerStreamContentType",
            "twitter:player:stream:content_type",
        ),
        ("twitterAppCountry", "twitter:app:country"),
        ("twitterAppNameIphone", "twitter:app:name:iphone"),
        ("twitterAppIdIphone", "twitter:app:id:iphone"),
        ("twitterAppUrlIphone", "twitter:app:url:iphone"),
        ("twitterAppNameIpad", "twitter:app:name:ipad"),
        ("twitterAppIdIpad", "twitter:app:id:ipad"),
        ("twitterAppUrlIpad", "twitter:app:url:ipad"),
        ("twitterAppNameGoogleplay", "twitter:app:name:googleplay"),
        ("twitterAppIdGoogleplay", "twitter:app:id:googleplay"),
        ("twitterAppUrlGoogleplay", "twitter:app:url:googleplay"),
    ] {
        data[field] = if twitter.is_empty() {
            Value::Null
        } else {
            json!(twitter.get(key).filter(|s| !s.is_empty()))
        };
    }
    data["jsonld"] = json!(
        nodes
            .iter()
            .filter(|n| n.name == "script" && n.attr("type") == Some("application/ld+json"))
            .filter_map(|n| serde_json::from_str::<Value>(&n.text()).ok())
            .filter(|v| v.is_object() || v.is_array())
            .collect::<Vec<_>>()
    );
    let mut icons: Vec<(String, u64, bool)> = Vec::new();
    for n in nodes.iter().filter(|n| n.name == "link") {
        let rel = n.attr("rel").unwrap_or("").to_ascii_lowercase();
        let rel: Vec<_> = rel.split(space).collect();
        let apple =
            rel.contains(&"apple-touch-icon") || rel.contains(&"apple-touch-icon-precomposed");
        if !apple && !rel.contains(&"icon") {
            continue;
        }
        let Some(icon_url) = nonempty(n.attr("href")).and_then(|s| base?.join(s).ok()) else {
            continue;
        };
        let svg = n
            .attr("type")
            .is_some_and(|s| s.eq_ignore_ascii_case("image/svg+xml"))
            || icon_url.path().to_ascii_lowercase().ends_with(".svg");
        let href = icon_url.to_string();
        let area = n
            .attr("sizes")
            .unwrap_or("")
            .to_ascii_lowercase()
            .split(space)
            .map(|s| {
                if s == "any" && svg {
                    return 9_007_199_254_740_991;
                }
                s.split_once('x')
                    .and_then(|(a, b)| {
                        Some(
                            a.parse::<u64>()
                                .ok()?
                                .saturating_mul(b.parse::<u64>().ok()?),
                        )
                    })
                    .unwrap_or(0)
            })
            .max()
            .unwrap_or(0);
        let area = if area == 0 && apple { 180 * 180 } else { area };
        if let Some(icon) = icons.iter_mut().find(|i| i.0 == href) {
            icon.1 = icon.1.max(area);
            icon.2 |= apple;
        } else {
            icons.push((href, area, apple));
        }
    }
    icons.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
    data["icon"] = json!(icons.first().map(|i| &i.0));
    data
}

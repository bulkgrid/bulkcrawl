//! Brave search seeding. Network transport is injectable for reference fixtures.
use crate::urls::{NormalizeOptions, normalize_url};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchOptions {
    pub max_urls: Option<f64>,
    pub count: Option<f64>,
    pub language: Option<String>,
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SearchConfig {
    pub api_key: String,
    pub safe_search: Option<String>,
}

pub fn seed_search(
    query: &str,
    options: &SearchOptions,
    config: &SearchConfig,
    mut fetch: impl FnMut(&str, &BTreeMap<String, String>) -> anyhow::Result<Value>,
) -> Vec<Value> {
    if query.is_empty() {
        return vec![];
    }
    let mut url = url::Url::parse("https://api.search.brave.com/res/v1/web/search").unwrap();
    {
        let mut params = url.query_pairs_mut();
        params.append_pair("q", query);
        if let Some(count) = options.count.filter(|n| *n != 0.0) {
            params.append_pair("count", &count.to_string());
        }
        if let Some(language) = options.language.as_ref().filter(|s| !s.is_empty()) {
            params.append_pair("search_lang", language);
        }
        if let Some(safe) = config.safe_search.as_ref().filter(|s| !s.is_empty()) {
            params.append_pair("safesearch", safe);
        }
        params.append_pair("offset", "0");
    }
    let headers = BTreeMap::from([
        ("X-Subscription-Token".into(), config.api_key.clone()),
        ("Accept".into(), "application/json".into()),
        ("Accept-Encoding".into(), "gzip".into()),
    ]);
    let Ok(data) = fetch(url.as_str(), &headers) else {
        return vec![];
    };
    let mut seen = HashSet::new();
    let mut discovered = vec![];
    for value in data
        .pointer("/web/results")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let Some(url) = value["url"].as_str().filter(|s| !s.is_empty())
            && seen.insert(url.to_owned())
        {
            discovered.push(value);
        }
        if discovered.len() as f64 >= options.max_urls.unwrap_or(f64::INFINITY) {
            break;
        }
    }
    let normal = NormalizeOptions {
        tracking_param_prefixes: Some(vec!["utm_".into()]),
        tracking_params: Some(vec!["gclid".into(), "fbclid".into()]),
        strip_trailing_slash: Some(true),
        ..Default::default()
    };
    let mut results = vec![];
    for row in discovered {
        let Some(url) = row["url"].as_str().and_then(|s| normalize_url(s, &normal)) else {
            continue;
        };
        let mut result = json!({"url":url});
        for key in ["title", "description", "language"] {
            if let Some(value) = row.get(key) {
                result[key] = value.clone();
            }
        }
        if let Some(age) = row
            .get("age")
            .filter(|v| !v.is_null())
            .or_else(|| row.get("page_age"))
        {
            result["age"] = age.clone();
        }
        results.push(result);
        if results.len() as f64 >= options.max_urls.unwrap_or(f64::INFINITY) {
            break;
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_reference_search_seeding() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../tests/search-contract.json")).unwrap();
        for case in cases {
            let options = serde_json::from_value(case["options"].clone()).unwrap();
            let result = seed_search(
                case["query"].as_str().unwrap(),
                &options,
                &SearchConfig {
                    api_key: "fixture".into(),
                    safe_search: Some("moderate".into()),
                },
                |url, headers| {
                    assert_eq!(headers["X-Subscription-Token"], "fixture");
                    let url = url::Url::parse(url).unwrap();
                    assert_eq!(url.host_str(), Some("api.search.brave.com"));
                    assert!(url.query_pairs().any(|(k, v)| k == "offset" && v == "0"));
                    Ok(case["data"].clone())
                },
            );
            assert_eq!(json!(result), case["expected"], "{}", case["options"]);
        }
        assert!(
            seed_search(
                "query",
                &SearchOptions::default(),
                &SearchConfig::default(),
                |_, _| anyhow::bail!("offline")
            )
            .is_empty()
        );
    }
}

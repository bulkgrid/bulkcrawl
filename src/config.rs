//! Configuration-file parsing and default merging live in Rust, not bindings.
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::path::Path;

pub fn load_json(input: &str) -> Result<String> {
    let mut value: Value = serde_json::from_str(input)?;
    if let Some(path) = value.as_str().filter(|s| !s.trim().is_empty()) {
        let path = std::path::absolute(path)?;
        let raw = std::fs::read_to_string(&path)
            .with_context(|| format!("Failed to load crawler config from {}", path.display()))?;
        value = parse_file(&path, &raw)
            .with_context(|| format!("Failed to load crawler config from {}", path.display()))?;
    }
    if value.is_null() || value == false || value == "" {
        value = json!({});
    }
    ensure!(
        value.is_object(),
        "Crawler configuration must be an object or a file path"
    );
    for (key, setting) in value.as_object().unwrap() {
        match key.as_str() {
            "stealth" => ensure!(setting.is_boolean(), "stealth must be a boolean"),
            "timeout" | "userAgent" | "proxy" | "markdown" | "location" | "blockAds" => {}
            "extraction" => {
                let _: bulkcrawl_core::extraction::Config =
                    serde_json::from_value(setting.clone())?;
            }
            "chunking" => {
                let _: bulkcrawl_core::chunking::Config = serde_json::from_value(setting.clone())?;
            }
            "repository" => {
                ensure!(setting.is_object(), "repository must be an object");
            }
            "respectRobotsTxt" => {
                ensure!(setting.is_boolean(), "respectRobotsTxt must be a boolean")
            }
            "crawlDelayMs" => ensure!(
                setting.as_u64().is_some_and(|v| v <= 60_000),
                "crawlDelayMs must be between 0 and 60000"
            ),
            "pacingMinMs" | "pacingMaxMs" => ensure!(
                setting.as_u64().is_some_and(|v| v <= 60_000),
                "{key} must be an integer between 0 and 60000"
            ),
            "networkPolicy" => {
                let _: bulkcrawl_core::network::Policy = serde_json::from_value(setting.clone())?;
            }
            "orchestrator" => {
                let memory = setting.get("memory").cloned().unwrap_or_else(|| json!({}));
                let memory: crate::memory::Config = serde_json::from_value(memory)?;
                memory.validate()?;
                ensure!(
                    setting.get("options").is_none(),
                    "Orchestrator default options are not yet supported"
                );
            }
            "webCrawler" => {
                let fields = setting
                    .as_object()
                    .context("webCrawler configuration must be an object")?;
                let mut check = setting.clone();
                for key in ["headless", "chromeChannel"] {
                    check.as_object_mut().unwrap().remove(key);
                }
                if let Some(headless) = fields.get("headless") {
                    ensure!(
                        headless == true,
                        "Headed browser configuration is not yet supported"
                    );
                }
                if let Some(channel) = fields.get("chromeChannel") {
                    ensure!(
                        channel == "chrome",
                        "Only the configured Chrome runtime is supported"
                    );
                }
                let _: crate::CrawlOptions = serde_json::from_value(check)
                    .context("Unsupported webCrawler configuration")?;
            }
            _ => anyhow::bail!("Unsupported crawler configuration: {key}"),
        }
    }
    Ok(serde_json::to_string(&value)?)
}
fn parse_file(path: &Path, raw: &str) -> Result<Value> {
    match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "json" => Ok(serde_json::from_str(raw)?),
        "yaml" | "yml" => Ok(serde_yaml::from_str(raw)?),
        _ => serde_json::from_str(raw)
            .or_else(|_| serde_yaml::from_str(raw))
            .map_err(Into::into),
    }
}
/// Only copy defaults the browser currently understands; reject unsupported
/// configuration explicitly until its feature is implemented.
pub fn defaults_json(config: &str, options: &str) -> Result<String> {
    let config: Value = serde_json::from_str(config)?;
    let mut options: Value = serde_json::from_str(options)?;
    ensure!(options.is_object(), "Crawl options must be an object");
    for key in [
        "respectRobotsTxt",
        "crawlDelayMs",
        "pacingMinMs",
        "pacingMaxMs",
        "networkPolicy",
        "stealth",
        "timeout",
        "blockAds",
        "userAgent",
        "location",
        "proxy",
        "chunking",
        "extraction",
        "markdown",
    ] {
        if options.get(key).is_none_or(Value::is_null)
            && let Some(value) = config
                .get("webCrawler")
                .and_then(|browser| browser.get(key))
                .or_else(|| config.get(key))
        {
            options[key] = value.clone();
        }
    }
    if let Some(browser) = config.get("webCrawler").and_then(Value::as_object) {
        for (key, value) in browser {
            if ["headless", "chromeChannel"].contains(&key.as_str()) {
                continue;
            }
            if options.get(key).is_none_or(Value::is_null) {
                options[key] = value.clone();
            }
        }
    }
    // Treat public-only access as a ceiling, including for per-call overrides.
    if config["networkPolicy"] == "public" || config["webCrawler"]["networkPolicy"] == "public" {
        options["networkPolicy"] = json!("public");
    }
    if let Some(repository) = config.get("repository") {
        options["__repository"] = repository.clone();
    }
    if let Some(memory) = config.pointer("/orchestrator/memory") {
        options["__memory"] = memory.clone();
    }
    Ok(serde_json::to_string(&options)?)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pacing_defaults_overrides_and_invalid_ranges() {
        let defaults: crate::CrawlOptions = serde_json::from_str("{}").unwrap();
        assert_eq!((defaults.pacing_min_ms, defaults.pacing_max_ms), (100, 400));
        let config = load_json(r#"{"pacingMinMs":20,"pacingMaxMs":80}"#).unwrap();
        let overridden: crate::CrawlOptions =
            serde_json::from_str(&defaults_json(&config, r#"{"pacingMinMs":40}"#).unwrap())
                .unwrap();
        assert_eq!(
            (overridden.pacing_min_ms, overridden.pacing_max_ms),
            (40, 80)
        );
        assert!(crate::validate_options(&overridden).is_ok());
        for value in [
            json!({"pacingMinMs":401}),
            json!({"pacingMinMs":100,"pacingMaxMs":0}),
            json!({"pacingMaxMs":60001}),
        ] {
            let options: crate::CrawlOptions = serde_json::from_value(value).unwrap();
            assert!(crate::validate_options(&options).is_err());
        }
        for value in [json!({"pacingMinMs":-1}), json!({"pacingMaxMs":0.5})] {
            assert!(load_json(&value.to_string()).is_err());
        }
        let options: crate::CrawlOptions =
            serde_json::from_value(json!({"pacingMinMs":0,"pacingMaxMs":0})).unwrap();
        assert!(crate::validate_options(&options).is_ok());
    }
    #[test]
    fn stealth_defaults_and_explicit_overrides() {
        for enabled in [false, true] {
            let config = load_json(&json!({"stealth":enabled}).to_string()).unwrap();
            let defaults: crate::CrawlOptions =
                serde_json::from_str(&defaults_json(&config, "{}").unwrap()).unwrap();
            assert_eq!(defaults.stealth, Some(enabled));
            let overridden: crate::CrawlOptions = serde_json::from_str(
                &defaults_json(&config, &json!({"stealth":!enabled}).to_string()).unwrap(),
            )
            .unwrap();
            assert_eq!(overridden.stealth, Some(!enabled));
        }
        let defaults: crate::CrawlOptions =
            serde_json::from_str(&defaults_json("{}", "{}").unwrap()).unwrap();
        assert_eq!(defaults.stealth, None);
        assert!(load_json(r#"{"stealth":"true"}"#).is_err());
        assert!(load_json(r#"{"webCrawler":{"stealth":"true"}}"#).is_err());
    }
    #[test]
    fn reads_json_yaml_and_extension_fallback() {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in [
            (
                "config.json",
                r#"{"timeout":1234,"webCrawler":{"useHttp":false}}"#,
            ),
            (
                "config.yaml",
                "timeout: 1234\nwebCrawler:\n  useHttp: false\n",
            ),
            ("config", "timeout: 1234\nwebCrawler:\n  useHttp: false\n"),
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, body).unwrap();
            let config = load_json(&serde_json::to_string(&path).unwrap()).unwrap();
            let merged: Value =
                serde_json::from_str(&defaults_json(&config, r#"{"timeout":22}"#).unwrap())
                    .unwrap();
            assert_eq!(merged["timeout"], 22);
            assert_eq!(merged["useHttp"], false);
        }
    }
}

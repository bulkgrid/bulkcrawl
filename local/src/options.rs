use anyhow::{Result, ensure};
use clap::{Args, ValueEnum};
#[cfg(feature = "mcp")]
use rmcp::schemars::{self, JsonSchema};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, Deserialize, ValueEnum)]
#[cfg_attr(feature = "mcp", derive(JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum BrowserMode {
    Auto,
    Always,
    Never,
}

#[derive(Clone, Debug, Default, Args, Deserialize)]
#[cfg_attr(feature = "mcp", derive(JsonSchema))]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PageOptions {
    /// Honor robots.txt. Enabled by default for crawl; opt in for scrape.
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub respect_robots_txt: Option<bool>,
    /// Minimum interval between requests to one origin, in milliseconds.
    #[arg(long, value_parser = clap::value_parser!(u64).range(0..=60000))]
    pub crawl_delay_ms: Option<u64>,
    /// Minimum randomized per-domain pause, in milliseconds (default 100).
    #[arg(long, value_parser = clap::value_parser!(u64).range(0..=60000))]
    pub pacing_min_ms: Option<u64>,
    /// Maximum randomized per-domain pause, in milliseconds (default 400).
    #[arg(long, value_parser = clap::value_parser!(u64).range(0..=60000))]
    pub pacing_max_ms: Option<u64>,
    /// Auto uses HTTP first; always renders; never starts Chrome.
    #[arg(long, value_enum)]
    pub browser: Option<BrowserMode>,
    /// Override automatic stealth fallback with true or false.
    #[arg(long, num_args = 0..=1, default_missing_value = "true", require_equals = true)]
    pub stealth: Option<bool>,
    /// Per-page timeout in milliseconds (1..150000).
    #[arg(long, value_parser = clap::value_parser!(u64).range(1..=150000))]
    pub timeout: Option<u64>,
    /// Comma-separated output formats: markdown,text,links,cleanHtml,rawHtml.
    #[arg(long, value_delimiter = ',')]
    pub formats: Option<Vec<String>>,
    /// CSS selector to wait for after navigation.
    #[arg(long)]
    pub wait_for_selector: Option<String>,
    /// Extra wait in milliseconds after loading.
    #[arg(long)]
    pub wait_after_load: Option<u64>,
    /// Browser language tags, without quality weights.
    #[arg(long, value_delimiter = ',')]
    pub languages: Option<Vec<String>>,
    /// IANA browser timezone, for example Europe/Stockholm.
    #[arg(long)]
    pub timezone: Option<String>,
}

impl PageOptions {
    pub fn value(&self) -> Result<Value> {
        let mut v = json!({});
        if let Some(respect) = self.respect_robots_txt {
            v["respectRobotsTxt"] = json!(respect);
        }
        if let Some(delay) = self.crawl_delay_ms {
            ensure!(delay <= 60_000, "crawlDelayMs must be between 0 and 60000");
            v["crawlDelayMs"] = json!(delay);
        }
        for (key, value) in [
            ("pacingMinMs", self.pacing_min_ms),
            ("pacingMaxMs", self.pacing_max_ms),
        ] {
            if let Some(value) = value {
                ensure!(value <= 60_000, "{key} must be between 0 and 60000");
                v[key] = json!(value);
            }
        }
        if let Some(mode) = self.browser {
            v["useHttp"] = json!(!matches!(mode, BrowserMode::Always));
            v["httpOnly"] = json!(matches!(mode, BrowserMode::Never));
        }
        if let Some(enabled) = self.stealth {
            v["stealth"] = json!(enabled);
        }
        if let Some(timeout) = self.timeout {
            ensure!(
                (1..=150_000).contains(&timeout),
                "timeout must be between 1 and 150000 ms"
            );
            v["timeout"] = json!(timeout);
        }
        if let Some(formats) = &self.formats {
            ensure!(
                !formats.is_empty()
                    && formats.iter().all(|f| [
                        "markdown",
                        "text",
                        "links",
                        "cleanHtml",
                        "rawHtml"
                    ]
                    .contains(&f.as_str())),
                "Unsupported output format"
            );
            v["formats"] = json!(formats);
        }
        if let Some(selector) = &self.wait_for_selector {
            v["waitForSelector"] = json!(selector);
        }
        if let Some(wait) = self.wait_after_load {
            ensure!(wait <= 150_000, "waitAfterLoad must be at most 150000 ms");
            v["waitAfterLoad"] = json!(wait);
        }
        if let Some(languages) = &self.languages {
            ensure!(
                !languages.is_empty()
                    && languages.len() <= 10
                    && languages.iter().all(|s| !s.is_empty()
                        && s.len() <= 35
                        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')),
                "languages must contain unweighted language tags"
            );
            v["location"]["languages"] = json!(languages);
        }
        if let Some(timezone) = &self.timezone {
            v["location"]["timezone"] = json!(timezone);
        }
        Ok(v)
    }
}

pub fn validate_url(input: &str) -> Result<()> {
    let url = url::Url::parse(input).map_err(|_| anyhow::anyhow!("Expected an HTTP(S) URL"))?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none(),
        "Expected an HTTP(S) URL without credentials"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_credentials_and_non_http_targets_without_echoing_them() {
        for value in [
            "file:///tmp/private",
            "https://user:secret@example.com",
            "javascript:alert(1)",
        ] {
            let error = validate_url(value).unwrap_err().to_string();
            assert!(!error.contains("secret"));
        }
        assert!(validate_url("http://127.0.0.1:8080/docs").is_ok());
    }

    #[test]
    fn validates_agent_options_before_io() {
        for value in [
            json!({"timeout":0}),
            json!({"languages":["sv;q=0.9"]}),
            json!({"formats":["unknown"]}),
            json!({"pacingMaxMs":60001}),
        ] {
            assert!(
                serde_json::from_value::<PageOptions>(value)
                    .unwrap()
                    .value()
                    .is_err()
            );
        }
        assert!(serde_json::from_value::<PageOptions>(json!({"__clientId":1})).is_err());
        let value =
            serde_json::from_value::<PageOptions>(json!({"browser":"never","stealth":false}))
                .unwrap()
                .value()
                .unwrap();
        assert_eq!(value["httpOnly"], true);
        assert_eq!(value["stealth"], false);
        let value = serde_json::from_value::<PageOptions>(json!({"pacingMinMs":0,"pacingMaxMs":0}))
            .unwrap()
            .value()
            .unwrap();
        assert_eq!(value["pacingMinMs"], 0);
        assert_eq!(value["pacingMaxMs"], 0);
    }
}

//! Callback-scoped browser/context commands; context IDs never come from callers.
use anyhow::{Context, Result, ensure};
use chromiumoxide::{
    Browser, Page,
    cdp::browser_protocol::{
        browser::GetVersionParams,
        storage::{ClearCookiesParams, GetCookiesParams, SetCookiesParams},
    },
};
use serde_json::{Value, json};

pub async fn command(
    browser: Option<&Browser>,
    page: Option<&Page>,
    context: Option<&str>,
    input: &Value,
) -> Result<Value> {
    macro_rules! execute {
        ($params:expr) => {{
            if let Some(browser) = browser {
                browser.execute($params).await?.result
            } else {
                page.context("This hook has no browser endpoint")?
                    .execute($params)
                    .await?
                    .result
            }
        }};
    }
    match input["method"].as_str().unwrap_or("") {
        "browser.version" => Ok(json!(execute!(GetVersionParams::default()).product)),
        "context.cookies" => {
            let context = context.context("This hook has no browser context")?;
            let params =
                serde_json::from_value::<GetCookiesParams>(json!({"browserContextId":context}))?;
            let result = execute!(params);
            let cookies = serde_json::to_value(result.cookies)?;
            project_cookies(&cookies, &input["urls"])
        }
        "context.addCookies" => {
            let context = context.context("This hook has no browser context")?;
            ensure!(input["cookies"].is_array(), "cookies must be an array");
            let params = serde_json::from_value::<SetCookiesParams>(
                json!({"browserContextId":context,"cookies":chromium_cookies(&input["cookies"])?}),
            )?;
            execute!(params);
            Ok(Value::Null)
        }
        "context.clearCookies" => {
            let context = context.context("This hook has no browser context")?;
            let filters = &input["options"];
            if ["name", "domain", "path"]
                .iter()
                .any(|key| filters.get(key).is_some())
            {
                let params = serde_json::from_value::<GetCookiesParams>(
                    json!({"browserContextId":context}),
                )?;
                let cookies = serde_json::to_value(execute!(params).cookies)?;
                let expired = expire_matching(&project_cookies(&cookies, &Value::Null)?, filters)?;
                if !expired.as_array().unwrap().is_empty() {
                    let params = serde_json::from_value::<SetCookiesParams>(
                        json!({"browserContextId":context,"cookies":chromium_cookies(&json!(expired))?}),
                    )?;
                    execute!(params);
                }
            } else {
                let params = serde_json::from_value::<ClearCookiesParams>(
                    json!({"browserContextId":context}),
                )?;
                execute!(params);
            }
            Ok(Value::Null)
        }
        _ => anyhow::bail!("Unsupported browser/context command"),
    }
}
fn expire_matching(cookies: &Value, filters: &Value) -> Result<Value> {
    let mut expired = vec![];
    for mut cookie in cookies.as_array().context("Invalid cookie list")?.clone() {
        if cookie_matches(&cookie, filters)? {
            cookie["value"] = json!("");
            cookie["expires"] = json!(0);
            expired.push(cookie);
        }
    }
    Ok(json!(expired))
}
fn cookie_matches(cookie: &Value, filters: &Value) -> Result<bool> {
    for key in ["name", "domain", "path"] {
        let filter = &filters[key];
        if filter.is_null() || filter == "" {
            continue;
        }
        let value = cookie[key].as_str().unwrap_or("");
        if let Some(text) = filter.as_str() {
            if text != value {
                return Ok(false);
            }
        } else {
            let pattern = filter["pattern"]
                .as_str()
                .context("Cookie filter must be a string or regex")?;
            let re = regress::Regex::with_flags(pattern, filter["flags"].as_str().unwrap_or(""))
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if re.find(value).is_none() {
                return Ok(false);
            }
        }
    }
    Ok(true)
}
fn chromium_cookies(cookies: &Value) -> Result<Value> {
    let mut result = rewrite_cookies(cookies)?;
    for cookie in result.as_array_mut().unwrap() {
        if let Some(site) = cookie["partitionKey"]
            .as_str()
            .filter(|site| !site.is_empty())
            .map(str::to_owned)
        {
            cookie["partitionKey"] = json!({"topLevelSite":site,"hasCrossSiteAncestor":cookie["_crHasCrossSiteAncestor"].as_bool().unwrap_or(true)});
        }
    }
    Ok(result)
}
fn rewrite_cookies(cookies: &Value) -> Result<Value> {
    let mut cookies = cookies
        .as_array()
        .context("cookies must be an array")?
        .clone();
    for cookie in &mut cookies {
        let url = cookie["url"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let domain = cookie["domain"].as_str().filter(|s| !s.is_empty());
        let path = cookie["path"].as_str().filter(|s| !s.is_empty());
        ensure!(
            url.is_some() || (domain.is_some() && path.is_some()),
            "Cookie should have a url or a domain/path pair"
        );
        ensure!(
            !(url.is_some() && domain.is_some()),
            "Cookie should have either url or domain"
        );
        ensure!(
            !(url.is_some() && path.is_some()),
            "Cookie should have either url or path"
        );
        if let Some(expires) = cookie["expires"].as_f64() {
            ensure!(
                expires == -1.0 || (0.0..=253402300799.0).contains(&expires),
                "Cookie should have a valid expires, only -1 or a positive number for the unix timestamp in seconds is allowed"
            );
        }
        if let Some(url) = url {
            ensure!(
                url != "about:blank",
                "Blank page can not have cookie \"{}\"",
                cookie["name"].as_str().unwrap_or("")
            );
            ensure!(
                !url.starts_with("data:"),
                "Data URL page can not have cookie \"{}\"",
                cookie["name"].as_str().unwrap_or("")
            );
            let parsed = url::Url::parse(&url)?;
            cookie["domain"] = json!(parsed.host_str().unwrap_or(""));
            let path = parsed.path();
            cookie["path"] = json!(&path[..path.rfind('/').map(|n| n + 1).unwrap_or(0)]);
            cookie["secure"] = json!(parsed.scheme() == "https");
        }
    }
    Ok(Value::Array(cookies))
}
fn project_cookies(cookies: &Value, urls: &Value) -> Result<Value> {
    let urls = match urls {
        Value::Null => vec![],
        Value::String(url) => vec![url::Url::parse(url)?],
        Value::Array(urls) => urls
            .iter()
            .map(|u| url::Url::parse(u.as_str().unwrap_or("")))
            .collect::<Result<Vec<_>, _>>()?,
        _ => anyhow::bail!("urls must be a string or array"),
    };
    Ok(Value::Array(
        cookies
            .as_array()
            .context("Invalid cookie response")?
            .iter()
            .filter(|cookie| {
                urls.is_empty()
                    || urls.iter().any(|url| {
                        let host = url.host_str().unwrap_or("");
                        let domain = cookie["domain"].as_str().unwrap_or("");
                        let domain_ok = format!(".{host}")
                            .ends_with(&format!(".{}", domain.trim_start_matches('.')));
                        let path_ok = url
                            .path()
                            .starts_with(cookie["path"].as_str().unwrap_or("/"));
                        domain_ok
                            && path_ok
                            && (cookie["secure"] != true
                                || url.scheme() == "https"
                                || host == "localhost"
                                || host.ends_with(".localhost"))
                    })
            })
            .map(|cookie| {
                let mut result = json!({});
                for key in [
                    "name", "value", "domain", "path", "expires", "httpOnly", "secure",
                ] {
                    result[key] = cookie[key].clone();
                }
                result["sameSite"] = cookie.get("sameSite").cloned().unwrap_or(json!("Lax"));
                if cookie["partitionKey"].is_object() {
                    result["partitionKey"] = cookie["partitionKey"]["topLevelSite"].clone();
                    result["_crHasCrossSiteAncestor"] =
                        cookie["partitionKey"]["hasCrossSiteAncestor"].clone();
                }
                result
            })
            .collect(),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matches_reference_cookie_contract() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/cookies-contract.json")).unwrap();
        for case in cases {
            let result = if case["kind"] == "filter" {
                project_cookies(&case["cookies"], &case["urls"])
            } else if case["kind"] == "clear" {
                expire_matching(&case["cookies"], &case["options"])
            } else {
                rewrite_cookies(&case["cookies"])
            };
            if let Some(error) = case["error"].as_str() {
                assert_eq!(result.unwrap_err().to_string(), error);
            } else {
                assert_eq!(result.unwrap(), case["expected"], "{case}");
            }
        }
    }
    #[test]
    fn filters_domains_paths_and_secure_cookies() {
        let cookie = json!([{"name":"test","value":"v","domain":".example.com","path":"/docs","expires":-1,"httpOnly":true,"secure":true}]);
        assert_eq!(
            project_cookies(&cookie, &json!("https://sub.example.com/docs/a")).unwrap()[0]["sameSite"],
            "Lax"
        );
        for url in ["https://notexample.com/docs", "http://example.com/docs"] {
            assert_eq!(project_cookies(&cookie, &json!(url)).unwrap(), json!([]));
        }
    }
}

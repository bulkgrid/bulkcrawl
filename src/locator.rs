//! CSS locators resolve against the current document on every operation.
use anyhow::{Context, Result, ensure};
use chromiumoxide::{Page, cdp::browser_protocol::input::InsertTextParams};
use serde_json::Value;
use std::time::Duration;

fn validate(input: &Value) -> Result<()> {
    ensure!(input["selector"].is_string(), "selector is required");
    ensure!(
        input["index"].is_null()
            || input["index"]
                .as_i64()
                .is_some_and(|n| (-9007199254740991..=9007199254740991).contains(&n)),
        "Invalid locator index"
    );
    match input["op"].as_str() {
        Some("count" | "allTextContents" | "textContent" | "innerText" | "isVisible" | "click") => {
        }
        Some("getAttribute") => ensure!(input["name"].is_string(), "name is required"),
        Some("fill") => ensure!(input["text"].is_string(), "text is required"),
        Some("waitFor") => ensure!(
            matches!(
                input["options"]["state"].as_str().unwrap_or("visible"),
                "attached" | "detached" | "visible" | "hidden"
            ),
            "Invalid selector state"
        ),
        _ => anyhow::bail!("Unsupported locator operation"),
    }
    Ok(())
}

pub async fn command(page: &Page, input: &Value, timeout: u64) -> Result<Value> {
    validate(input)?;
    let limit = input["options"]["timeout"]
        .as_u64()
        .filter(|v| *v > 0)
        .unwrap_or(timeout)
        .min(timeout);
    let expression = format!(
        "({})({})",
        include_str!("locator.js"),
        serde_json::json!({"op":input["op"], "selector":input["selector"], "index":input["index"], "name":input["name"], "options":{"state":input["options"]["state"]}})
    );
    tokio::time::timeout(Duration::from_millis(limit), async {
        loop {
            let result = crate::actions::evaluate(page, expression.clone()).await?;
            if result["ready"] == true {
                match input["op"].as_str() {
                    Some("click") => {
                        crate::actions::click_point(
                            page,
                            result["x"].as_f64().context("Missing click position")?,
                            result["y"].as_f64().context("Missing click position")?,
                        )
                        .await?
                    }
                    Some("fill") => {
                        page.execute(InsertTextParams::new(input["text"].as_str().unwrap()))
                            .await?;
                    }
                    _ => (),
                }
                return Ok::<_, anyhow::Error>(result.get("value").cloned().unwrap_or(Value::Null));
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .context("Locator timed out")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_invalid_operations_before_browser_io() {
        for fields in [
            json!({"op":"fill"}),
            json!({"op":"click","index":1.5}),
            json!({"op":"waitFor","options":{"state":"unknown"}}),
            json!({"op":"unknown"}),
        ] {
            let mut input = fields;
            input["selector"] = json!(".fixture");
            assert!(validate(&input).is_err());
        }
    }
}

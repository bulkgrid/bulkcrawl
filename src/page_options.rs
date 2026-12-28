//! Browser-only DOM operations adapted from the reference crawler.
use crate::{CrawlOptions, actions::evaluate};
use anyhow::{Result, bail};
use chromiumoxide::Page;
use serde_json::{Value, json};
async fn script(page: &Page, source: &str, argument: Value) -> Result<Value> {
    evaluate(page, format!("({source})({argument})")).await
}
/// A selector can appear before its data. Preserve time for capture even
/// when a page leaves an indeterminate progress bar on screen indefinitely.
pub async fn wait_for_content(
    page: &Page,
    deadline: tokio::time::Instant,
    capture: bool,
    check_first_paint: bool,
) -> Option<String> {
    use std::time::Duration;
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    let budget = (remaining / 3).min(Duration::from_millis(1500));
    if budget < Duration::from_millis(100) {
        return None;
    }
    // This is a best-effort hint. A navigation or a missing execution context
    // must not turn a ready page into a failed capture.
    let wait = format!(
        "({})({}, {check_first_paint})",
        include_str!("wait_for_content.js"),
        budget.as_millis()
    );
    let limit = budget + Duration::from_millis(50);
    if !capture {
        let _ = tokio::time::timeout(limit, evaluate(page, wait)).await;
        return None;
    }
    // Match Page::content's doctype + document element serialization, in
    // the same evaluation as the readiness check. On a navigation, error
    // or timeout the caller falls back to the ordinary retrieval path.
    let expression = format!(
        r#"{wait}.then(() =>
            (document.doctype ? new XMLSerializer().serializeToString(document.doctype) : '') +
            (document.documentElement?.outerHTML || ''))"#
    );
    tokio::time::timeout(limit, page.evaluate_expression(expression))
        .await
        .ok()?
        .ok()?
        .into_value()
        .ok()
}
pub async fn before_actions(page: &Page, options: &CrawlOptions) -> Result<()> {
    if let Some(behavior) = &options.body_visibility_behavior {
        let state = script(
            page,
            include_str!("page_scripts/ensureBodyVisibility.js"),
            Value::Null,
        )
        .await?;
        if state["isVisible"] != true {
            let message = if state["hasBody"] == true {
                format!("Body element is hidden: {}", state["info"])
            } else {
                "Document body element is missing".into()
            };
            if behavior == "error" {
                bail!("{message}");
            }
            eprintln!("{message}");
        }
    }
    if options.wait_for_images
        && let Err(e) = script(
            page,
            include_str!("page_scripts/waitForImages.js"),
            json!(options.timeout),
        )
        .await
    {
        eprintln!("Failed to wait for images: {e}");
    }
    Ok(())
}
pub async fn after_actions(page: &Page, options: &CrawlOptions) {
    if options.process_iframes
        && let Err(e) = inline_iframes(page).await
    {
        eprintln!("Failed to process iframes: {e}");
    }
    for (enabled, source) in [
        (
            options.remove_consent_popups,
            include_str!("page_scripts/removeConsentPopups.js"),
        ),
        (
            options.remove_overlay_elements,
            include_str!("page_scripts/removeOverlayElements.js"),
        ),
    ] {
        if enabled && let Err(e) = script(page, source, Value::Null).await {
            eprintln!("Page cleanup failed; continuing: {e}");
        }
    }
}
pub async fn content(page: &Page, options: &CrawlOptions) -> Result<String> {
    let Some(selectors) = options.css_selector.as_deref().filter(|s| !s.is_empty()) else {
        return Ok(page.content().await?);
    };
    let selectors = selectors
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>();
    if selectors.is_empty() {
        bail!("cssSelector option must include at least one selector");
    }
    let result = script(
        page,
        include_str!("page_scripts/extractCssSelectorContent.js"),
        json!({"selectors":selectors}),
    )
    .await?;
    if result["fragments"].as_u64().unwrap_or(0) == 0 {
        bail!(
            "Failed to extract content for selector(s) \"{}\": No elements matched selector(s): {}",
            selectors.join(", "),
            selectors.join(", ")
        );
    }
    Ok(format!(
        "<div class=\"crawl4ai-result\">\n{}\n</div>",
        result["html"].as_str().unwrap_or("")
    ))
}

pub async fn location(page: &Page, options: &CrawlOptions) -> Result<()> {
    use chromiumoxide::cdp::browser_protocol::emulation::{
        SetLocaleOverrideParams, SetTimezoneOverrideParams, SetUserAgentOverrideParams,
    };
    let Some(location) = &options.location else {
        return Ok(());
    };
    if let Some(timezone) = location
        .timezone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        page.execute(SetTimezoneOverrideParams::new(timezone))
            .await?;
    }
    if let Some(locale) = location
        .languages
        .as_ref()
        .and_then(|v| v.first())
        .filter(|s| !s.is_empty())
    {
        page.execute(SetLocaleOverrideParams {
            locale: Some(locale.clone()),
        })
        .await?;
    }
    if let Some(languages) = &location.languages {
        // CDP takes language tags, not an already-weighted HTTP header. Chrome
        // computes the q values and exposes the same tags in navigator.languages.
        let language = if languages.is_empty() {
            "en-US,en".into()
        } else {
            languages.join(",")
        };
        // An empty UA preserves Chrome's native UA and client hints. Re-sending
        // navigator.userAgent without metadata clears the native UA-CH profile.
        let mut params =
            SetUserAgentOverrideParams::new(options.user_agent.clone().unwrap_or_default());
        params.accept_language = Some(language);
        page.execute(params).await?;
    }
    Ok(())
}

async fn inline_iframes(page: &Page) -> Result<()> {
    use chromiumoxide::cdp::{
        browser_protocol::dom::DescribeNodeParams, js_protocol::runtime::EvaluateParams,
    };
    let elements = page.find_elements("iframe").await?;
    for (index, element) in elements.into_iter().enumerate() {
        let result: Result<()> = async {
            element.call_js_fn(
                format!("function(){{this.setAttribute('data-crawl-iframe-id','crawl-iframe-{index}')}}"),
                false,
            ).await?;
            let node = page.execute(
                DescribeNodeParams::builder().backend_node_id(element.backend_node_id).build()
            ).await?.result.node;
            let Some(frame) = node.frame_id else { return Ok(()) };
            let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(30);
            let context = loop {
                if let Some(context) = page.frame_execution_context(frame.clone()).await? {
                    break context;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Ok(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            };
            loop {
                let mut ready = EvaluateParams::new("document.readyState");
                ready.context_id = Some(context);
                ready.return_by_value = Some(true);
                let state = page.evaluate_expression(ready).await?;
                if state.value().and_then(|v| v.as_str()) == Some("complete")
                    || tokio::time::Instant::now() >= deadline
                {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            let mut params = EvaluateParams::new("document.body?.innerHTML ?? ''");
            params.context_id = Some(context);
            params.return_by_value = Some(true);
            let html = page.evaluate_expression(params).await?.value()
                .and_then(|v| v.as_str()).unwrap_or("").to_owned();
            element.call_js_fn(
                format!("function(){{const wrapper=document.createElement('div');wrapper.innerHTML={};wrapper.setAttribute('data-crawl-iframe-content','crawl-iframe-{index}');this.replaceWith(wrapper)}}", serde_json::to_string(&html)?),
                false,
            ).await?;
            Ok(())
        }.await;
        if let Err(e) = result {
            eprintln!("Failed to inline iframe content: {e}");
        }
    }
    Ok(())
}

//! Rust orchestration over Chromium input primitives. Action failures continue,
//! matching WebCrawler.executeBrowserActions; explicit page commands reject.
use anyhow::{Context, Result, ensure};
use bulkcrawl_core::contract::CrawlAction;
use chromiumoxide::{
    Page,
    cdp::{
        browser_protocol::input::{
            DispatchKeyEventParams, DispatchKeyEventType, DispatchMouseEventParams,
            DispatchMouseEventType, InsertTextParams, MouseButton,
        },
        js_protocol::runtime::EvaluateParams,
    },
};
use serde_json::{Value, json};
use std::time::Duration;

pub async fn evaluate(page: &Page, expression: String) -> Result<Value> {
    // Match the reference adapter's explicit main-world escape for injected state.
    if page.is_stealth()
        && ["__console", "__captured", "__error", "window.__"]
            .iter()
            .any(|name| expression.contains(name))
    {
        return evaluate_main(page, expression).await;
    }
    let mut params = EvaluateParams::new(expression);
    params.await_promise = Some(true);
    params.return_by_value = Some(true);
    loop {
        match page.evaluate_expression(params.clone()).await {
            Ok(result) => return Ok(result.into_value::<Value>().unwrap_or(Value::Null)),
            // A commit can arrive before chromiumoxide replaces the old context
            // ID. Chrome rejected the command before evaluating any JavaScript,
            // so retrying this specific error cannot repeat script side effects.
            // The caller's crawl/hook deadline still bounds this future.
            Err(chromiumoxide::error::CdpError::Chrome(error))
                if error.code == -32000
                    && error.message == "Cannot find context with specified id" =>
            {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            Err(error) => return Err(error.into()),
        }
    }
}

pub async fn evaluate_main(page: &Page, expression: String) -> Result<Value> {
    let mut params = EvaluateParams::new(expression);
    params.await_promise = Some(true);
    params.return_by_value = Some(true);
    let response = page.execute(params).await?.result;
    if response.exception_details.is_some() {
        anyhow::bail!("Page JavaScript evaluation failed");
    }
    Ok(response.result.value.unwrap_or(Value::Null))
}
pub async fn wait_selector(page: &Page, selector: &str, timeout: u64) -> Result<()> {
    wait_selector_state(page, selector, "visible", timeout).await
}
async fn wait_selector_state(page: &Page, selector: &str, state: &str, timeout: u64) -> Result<()> {
    wait_and_capture(page, selector, state, timeout, false)
        .await
        .map(|_| ())
}

// A string is a completed read. A boolean reports only the selector state,
// so pages with pending content can run the full readiness check as usual.
pub(crate) async fn wait_and_capture(
    page: &Page,
    selector: &str,
    state: &str,
    timeout: u64,
    capture: bool,
) -> Result<Option<String>> {
    ensure!(
        ["attached", "detached", "visible", "hidden"].contains(&state),
        "Invalid selector state"
    );
    // Keep the host deadline authoritative and bound the lifetime of a page
    // observer even if an interactive command is cancelled mid-evaluation.
    let expression = format!(
        "{}({}, '{}', {})",
        include_str!("page_scripts/waitForSelector.js"),
        serde_json::to_string(selector)?,
        state,
        timeout.min(1000)
    );
    let started = tokio::time::Instant::now();
    tokio::time::timeout(Duration::from_millis(timeout), async {
        let mut retry_ms = 4;
        loop {
            let request = if capture {
                let remaining = timeout.saturating_sub(started.elapsed().as_millis() as u64);
                format!(
                    "({})({expression}, {remaining})",
                    include_str!("page_scripts/readySnapshot.js")
                )
            } else {
                expression.clone()
            };
            match evaluate(page, request).await {
                Ok(Value::Bool(true)) => return Ok(None),
                Ok(Value::String(html)) if capture => return Ok(Some(html)),
                Ok(_) => retry_ms = 4,
                // A navigation discards the observer with its document. Only
                // reissue this read-only wait, never an arbitrary page action.
                Err(error) if matches!(
                    error.downcast_ref::<chromiumoxide::error::CdpError>(),
                    Some(chromiumoxide::error::CdpError::Chrome(e))
                        if e.code == -32000 && (e.message.starts_with("Execution context was destroyed")
                            || e.message == "Inspected target navigated or closed")
                ) => {
                    tokio::time::sleep(Duration::from_millis(retry_ms)).await;
                    retry_ms = (retry_ms * 2).min(50);
                }
                Err(error) => return Err(error),
            }
        }
    })
    .await
    .context("Selector wait timed out")?
}

async fn click(page: &Page, selector: &str, all: bool) -> Result<()> {
    let elements = if all {
        page.find_elements(selector).await?
    } else {
        vec![page.find_element(selector).await?]
    };
    for element in elements {
        let point = element.scroll_into_view().await?.clickable_point().await?;
        click_point(page, point.x, point.y).await?;
    }
    Ok(())
}
pub(crate) async fn click_point(page: &Page, x: f64, y: f64) -> Result<()> {
    let down = DispatchMouseEventParams::builder()
        .r#type(DispatchMouseEventType::MousePressed)
        .x(x)
        .y(y)
        .button(MouseButton::Left)
        .click_count(1)
        .build()
        .map_err(anyhow::Error::msg)?;
    page.execute(down).await?;
    tokio::time::sleep(Duration::from_millis(100)).await;
    let up = DispatchMouseEventParams::builder()
        .r#type(DispatchMouseEventType::MouseReleased)
        .x(x)
        .y(y)
        .button(MouseButton::Left)
        .click_count(1)
        .build()
        .map_err(anyhow::Error::msg)?;
    page.execute(up).await?;
    Ok(())
}
pub async fn press(page: &Page, key: &str) -> Result<()> {
    let mut parts = key.split('+').collect::<Vec<_>>();
    let key = parts.pop().unwrap_or("");
    let mut modifiers = 0;
    for part in parts {
        modifiers |= match part {
            "Alt" => 1,
            "Control" => 2,
            "Meta" => 4,
            "Shift" => 8,
            "ControlOrMeta" => {
                if cfg!(target_os = "macos") {
                    4
                } else {
                    2
                }
            }
            _ => anyhow::bail!("Unknown key modifier: {part}"),
        };
    }
    let definition =
        chromiumoxide::keys::get_key_definition(key).context("Unknown keyboard key")?;
    let builder = DispatchKeyEventParams::builder()
        .key(definition.key)
        .code(definition.code)
        .windows_virtual_key_code(definition.key_code)
        .modifiers(modifiers);
    let mut down = builder.clone().r#type(DispatchKeyEventType::KeyDown);
    if modifiers & 7 == 0 {
        if let Some(text) = definition.text {
            down = down.text(text);
        } else if definition.key.len() == 1 {
            down = down.text(definition.key);
        }
    }
    page.execute(down.build().map_err(anyhow::Error::msg)?)
        .await?;
    page.execute(
        builder
            .r#type(DispatchKeyEventType::KeyUp)
            .build()
            .map_err(anyhow::Error::msg)?,
    )
    .await?;
    Ok(())
}
pub async fn command(page: &Page, input: &Value, timeout: u64) -> Result<Value> {
    let selector = || input["selector"].as_str().context("selector is required");
    let method = input["method"].as_str().unwrap_or("");
    match method {
        "locator" => return crate::locator::command(page, input, timeout).await,
        "setExtraHTTPHeaders" => {
            let headers = input["headers"]
                .as_object()
                .context("headers must be an object")?;
            ensure!(
                headers.values().all(Value::is_string),
                "Header values must be strings"
            );
            let params = serde_json::from_value::<
                chromiumoxide::cdp::browser_protocol::network::SetExtraHttpHeadersParams,
            >(json!({"headers":headers}))?;
            page.execute(params).await?;
        }
        "setViewportSize" => {
            let size = &input["viewportSize"];
            for key in ["width", "height"] {
                ensure!(
                    size[key]
                        .as_u64()
                        .is_some_and(|v| v > 0 && v <= i32::MAX as u64),
                    "Viewport dimensions must be positive integers"
                );
            }
            let params = serde_json::from_value::<
                chromiumoxide::cdp::browser_protocol::emulation::SetDeviceMetricsOverrideParams,
            >(
                json!({"width":size["width"],"height":size["height"],"screenWidth":size["width"],"screenHeight":size["height"],"deviceScaleFactor":1,"mobile":false}),
            )?;
            page.execute(params).await?;
        }
        "addInitScript" => {
            let script = input["expression"]
                .as_str()
                .context("expression is required")?;
            page.execute(chromiumoxide::cdp::browser_protocol::page::AddScriptToEvaluateOnNewDocumentParams::new(script)).await?;
        }

        "evaluate" => {
            return evaluate(
                page,
                input["expression"]
                    .as_str()
                    .context("expression is required")?
                    .into(),
            )
            .await;
        }
        "goto" => {
            let url = input["url"].as_str().context("url is required")?;
            let parsed = url::Url::parse(url)?;
            ensure!(
                matches!(parsed.scheme(), "http" | "https"),
                "Expected an HTTP(S) URL"
            );
            let wait = input["options"]["waitUntil"].as_str().unwrap_or("load");
            ensure!(
                ["commit", "domcontentloaded", "load", "networkidle"].contains(&wait),
                "Invalid waitUntil"
            );
            let limit = input["options"]["timeout"]
                .as_u64()
                .filter(|n| *n > 0)
                .unwrap_or(timeout)
                .min(timeout);
            let mut navigation = crate::navigation::Navigation::subscribe(page).await?;
            tokio::time::timeout(
                Duration::from_millis(limit),
                navigation.goto(page, url, wait),
            )
            .await
            .context("Navigation timed out")??;
            return Ok(navigation.latest().map_or(Value::Null, |response| {
                json!({"url":response.url,"status":response.status,"headers":response.headers.inner()})
            }));
        }
        "waitForFunction" => {
            let expression = input["expression"]
                .as_str()
                .context("expression is required")?;
            // Playwright evaluates string predicates and invokes the result when
            // it is a function; treating the function object as truthy is wrong.
            let expression = format!(
                "const predicate=eval({});return Boolean(await(typeof predicate==='function'?predicate():predicate));",
                serde_json::to_string(expression)?
            );
            let limit = input["options"]["timeout"]
                .as_u64()
                .filter(|n| *n > 0)
                .unwrap_or(timeout)
                .min(timeout);
            let poll = input["options"]["polling"].as_u64().unwrap_or(16).max(1);
            tokio::time::timeout(Duration::from_millis(limit), async {
                loop {
                    if evaluate(page, format!("(async()=>{{{expression}}})()")).await? == true {
                        return Ok::<_, anyhow::Error>(());
                    }
                    tokio::time::sleep(Duration::from_millis(poll)).await;
                }
            })
            .await
            .context("Function wait timed out")??;
        }
        "title" => return evaluate(page, "document.title".into()).await,
        "textContent" | "innerText" | "getAttribute" => {
            wait_selector_state(page, selector()?, "attached", timeout).await?;
            let property = match method {
                "textContent" => "textContent",
                "innerText" => "innerText",
                _ => "",
            };
            let target = format!(
                "document.querySelector({})",
                serde_json::to_string(selector()?)?
            );
            let expression = if method == "getAttribute" {
                format!(
                    "{target}.getAttribute({})",
                    serde_json::to_string(input["name"].as_str().context("name is required")?)?
                )
            } else {
                format!("{target}.{property}")
            };
            return evaluate(page, expression).await;
        }
        "content" => return Ok(json!(page.content().await?)),
        "url" => return Ok(json!(page.url().await?)),
        "click" => {
            wait_selector(page, selector()?, timeout).await?;
            click(page, selector()?, false).await?;
        }
        "clickAll" => click(page, selector()?, true).await?,
        "fill" => {
            wait_selector(page, selector()?, timeout).await?;
            let selected=evaluate(page,format!("(()=>{{const e=document.querySelector({});if(e.disabled||e.readOnly)throw Error('Element is not editable');e.focus();if(e.isContentEditable){{const r=document.createRange();r.selectNodeContents(e);const s=getSelection();s.removeAllRanges();s.addRange(r);}}else if(typeof e.select==='function'){{e.select();}}else throw Error('Element is not editable');return true;}})()",serde_json::to_string(selector()?)?)).await?;
            ensure!(selected == true, "Element is not editable");
            page.execute(InsertTextParams::new(
                input["text"].as_str().context("text is required")?,
            ))
            .await?;
        }
        "press" => press(page, input["key"].as_str().context("key is required")?).await?,
        "waitForSelector" => {
            let requested = input["options"]["timeout"]
                .as_u64()
                .filter(|n| *n > 0)
                .unwrap_or(timeout)
                .min(timeout);
            wait_selector_state(
                page,
                selector()?,
                input["options"]["state"].as_str().unwrap_or("visible"),
                requested,
            )
            .await?;
        }
        "waitForTimeout" => {
            tokio::time::sleep(Duration::from_millis(
                input["milliseconds"]
                    .as_f64()
                    .unwrap_or(0.0)
                    .max(0.0)
                    .min(i32::MAX as f64) as u64,
            ))
            .await
        }
        "scroll" => {
            if let (Some(x), Some(y)) = (input["x"].as_f64(), input["y"].as_f64()) {
                page.execute(
                    DispatchMouseEventParams::builder()
                        .r#type(DispatchMouseEventType::MouseWheel)
                        .x(0.0)
                        .y(0.0)
                        .delta_x(x)
                        .delta_y(y)
                        .build()
                        .map_err(anyhow::Error::msg)?,
                )
                .await?;
            } else {
                evaluate(page, "window.scrollTo(0,document.body.scrollHeight)".into()).await?;
            }
        }
        _ => anyhow::bail!("Unsupported page command"),
    }
    Ok(Value::Null)
}
pub fn plan(action: &CrawlAction) -> Option<Value> {
    let nonempty = |v: &Option<String>| v.as_ref().is_some_and(|s| !s.is_empty());
    match action.kind.as_str() {
        "evaluate" if nonempty(&action.expression) => {
            Some(json!({"method":"evaluate","expression":action.expression}))
        }
        "click" if nonempty(&action.selector) => {
            Some(json!({"method":"clickAll","selector":action.selector}))
        }
        "type" if nonempty(&action.selector) && nonempty(&action.text) => {
            Some(json!({"method":"fill","selector":action.selector,"text":action.text}))
        }
        "wait" if action.milliseconds.is_some_and(|n| n != 0.0) => {
            Some(json!({"method":"waitForTimeout","milliseconds":action.milliseconds}))
        }
        "wait" if nonempty(&action.selector) => {
            Some(json!({"method":"waitForSelector","selector":action.selector}))
        }
        "scroll" => Some(json!({"method":"scroll","x":action.x,"y":action.y})),
        "press" if nonempty(&action.key) => Some(json!({"method":"press","key":action.key})),
        _ => None,
    }
}
pub async fn run(page: &Page, actions: &[CrawlAction]) -> Result<()> {
    for action in actions {
        if let Some(input) = plan(action)
            && command(page, &input, 30_000).await.is_err()
        {
            eprintln!("Browser action failed ({}); continuing", action.kind);
            continue;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Ok(())
}

/// Default reference interaction helper: only scroll pages with loading markers,
/// stop once body text length stabilizes, and bound attempts by both 100 and the
/// enclosing crawl deadline. Virtual-scroll configuration is a separate feature.
pub async fn scroll_loading_content(page: &Page) -> Result<()> {
    let selectors = [
        "loading",
        "spinner",
        "skeleton",
        "placeholder",
        "shimmer",
        "pulse",
        "animate",
        "fade",
        "progress",
        "indicator",
        "wait",
        "pending",
        "buffering",
        "processing",
        "fetching",
        "requesting",
        "updating",
        "refreshing",
    ]
    .iter()
    .map(|word| format!("[class*=\"{word}\"]"))
    .collect::<Vec<_>>()
    .join(",");
    let count = evaluate(
        page,
        format!(
            "document.querySelectorAll({}).length",
            serde_json::to_string(&selectors)?
        ),
    )
    .await?;
    if count.as_u64().unwrap_or(0) == 0 {
        return Ok(());
    }
    let height = evaluate(page, "window.innerHeight".into())
        .await?
        .as_f64()
        .unwrap_or(0.0);
    if height <= 0.0 {
        return Ok(());
    }
    let mut length = 0;
    let mut total = 0.0;
    for _ in 0..100 {
        let current = evaluate(page, "document.body.textContent?.length || 0".into())
            .await?
            .as_u64()
            .unwrap_or(0);
        if length == current {
            break;
        }
        length = current;
        total += height;
        command(
            page,
            &json!({"method":"scroll","x":0,"y":height*2.0}),
            30_000,
        )
        .await?;
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    command(page, &json!({"method":"scroll","x":0,"y":-total}), 30_000).await?;
    Ok(())
}

pub async fn screenshot(
    page: &Page,
    kind: &bulkcrawl_core::contract::ScreenshotType,
) -> Result<bulkcrawl_core::contract::Screenshot> {
    use base64::Engine;
    use bulkcrawl_core::contract::{Screenshot, ScreenshotType};
    use chromiumoxide::{
        cdp::browser_protocol::page::{CaptureScreenshotFormat, Viewport},
        page::ScreenshotParams,
    };
    let full = *kind == ScreenshotType::FullPageScreenshot;
    let dimensions = evaluate(page, format!("[window.innerWidth, {}]", if full {"Math.max(document.body.scrollHeight,document.body.offsetHeight,document.documentElement.clientHeight,document.documentElement.scrollHeight,document.documentElement.offsetHeight)"} else {"window.innerHeight"})).await?;
    let width = dimensions[0]
        .as_u64()
        .context("Screenshot width unavailable")?;
    let height = dimensions[1]
        .as_u64()
        .context("Screenshot height unavailable")?;
    let params = ScreenshotParams::builder()
        .format(CaptureScreenshotFormat::Jpeg)
        .quality(80)
        .clip(Viewport {
            x: 0.0,
            y: 0.0,
            width: width as f64,
            height: height as f64,
            scale: 1.0,
        })
        .capture_beyond_viewport(full)
        .build();
    let bytes = page.screenshot(params).await?;
    Ok(Screenshot {
        data: base64::engine::general_purpose::STANDARD.encode(bytes),
        format: "jpeg".into(),
        width,
        height,
    })
}

/// Preserve replaced virtual-list rows while orchestrating scrolls in Rust.
pub async fn virtual_scroll(
    page: &Page,
    config: &bulkcrawl_core::contract::VirtualScrollConfig,
) -> Result<()> {
    let selector = serde_json::to_string(&config.container_selector)?;
    let query = format!("document.querySelector({selector})");
    let initial=evaluate(page,format!("(()=>{{const e={query};if(!e)throw Error('Virtual scroll container not found');return {{html:e.innerHTML,height:e.offsetHeight,pageHeight:innerHeight}};}})()")).await?;
    ensure!(initial.is_object(), "Virtual scroll container not found");
    let amount = config
        .scroll_by
        .as_ref()
        .and_then(Value::as_f64)
        .unwrap_or_else(|| {
            if config.scroll_by.as_ref().and_then(Value::as_str) == Some("page_height") {
                initial["pageHeight"].as_f64().unwrap_or(0.0)
            } else {
                initial["height"].as_f64().unwrap_or(0.0)
            }
        });
    let mut previous = initial["html"].as_str().unwrap_or("").to_owned();
    let mut chunks = vec![];
    let mut count = 0.0;
    while count < config.scroll_count.unwrap_or(10.0) {
        evaluate(
            page,
            format!("(()=>{{const e={query};e.scrollTop+={amount};}})()"),
        )
        .await?;
        tokio::time::sleep(Duration::from_secs_f64(
            config.wait_after_scroll.unwrap_or(0.5).max(0.0),
        ))
        .await;
        let value=evaluate(page,format!("(()=>{{const e={query};return {{html:e.innerHTML,end:e.scrollTop+e.clientHeight>=e.scrollHeight-10}};}})()")).await?;
        let current = value["html"]
            .as_str()
            .context("Virtual scroll container unavailable")?
            .to_owned();
        if current != previous && !current.starts_with(&previous) {
            chunks.push(previous);
        }
        previous = current.clone();
        count += 1.0;
        if value["end"] == true {
            if !chunks.is_empty() {
                chunks.push(current);
            }
            break;
        }
    }
    if !chunks.is_empty() {
        let chunks = serde_json::to_string(&chunks)?;
        let nodes=evaluate(page,format!("(()=>{{const temp=document.createElement('div'),out=[];for(const chunk of {chunks}){{temp.innerHTML=chunk;for(const e of temp.children)out.push({{html:e.outerHTML,text:e.innerText}});}}return out;}})()")).await?;
        let mut seen = std::collections::HashSet::new();
        let mut html = vec![];
        for node in nodes
            .as_array()
            .context("Invalid virtual scroll snapshot")?
        {
            let normalized = node["text"]
                .as_str()
                .unwrap_or("")
                .to_lowercase()
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect::<String>();
            if seen.insert(normalized) {
                html.push(node["html"].as_str().unwrap_or(""));
            }
        }
        let html = serde_json::to_string(&html.join("\n"))?;
        evaluate(page, format!("{query}.innerHTML={html}")).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    #[ignore = "requires a working Chrome executable"]
    async fn capture_only_finished_documents_with_the_selector() -> Result<()> {
        let options: crate::CrawlOptions = serde_json::from_str(r#"{"timeout":10000}"#)?;
        let mut session = crate::BrowserSession::launch(Duration::from_secs(10), &options).await?;
        let result = async {
            let page = session.browser.new_page("about:blank").await?;
            evaluate(&page, r#"document.open();document.write('<!doctype html><main><h1>Catalogue</h1></main>');document.close();true"#.into()).await?;
            let ready = wait_and_capture(&page, "main h1", "visible", 1500, true).await?;
            assert_eq!(ready, Some(page.content().await?));
            for html in [
                r#"<div aria-busy="true">Pending</div>"#,
                "<progress></progress>",
                r#"<span role="progressbar"></span>"#,
                "<pre><code></code></pre><pre><code></code></pre>",
                r#"<div style="MIN-HEIGHT:5px"><!----></div>"#,
                "<fieldset><legend>Filter</legend><!----></fieldset>",
                "<table><thead><tr><th>Title</th></tr></thead><tbody><!----></tbody></table>",
                r#"<div role="grid" aria-colcount="5"></div>"#,
                r#"<div role="tabpanel"></div>"#,
                r#"<span class="loading"></span>"#,
                r#"<i class="Spinner"></i>"#,
                r#"<div class="tile-skeleton"></div>"#,
            ] {
                evaluate(&page, format!("document.body.innerHTML='<main><h1>Catalogue</h1>'+{}+'</main>';true",serde_json::to_string(html)?)).await?;
                assert!(wait_and_capture(&page,"main h1","visible",1500,true).await?.is_none(),"{html}");
            }
            evaluate(&page, r#"document.body.innerHTML='<main></main>';setTimeout(()=>{
                const main = document.querySelector('main');
                main.innerHTML = '<h2>Results</h2><p>0</p>';
                queueMicrotask(() => requestAnimationFrame(() => {
                    main.lastChild.textContent = 'Loading';
                    requestAnimationFrame(() => main.lastChild.textContent = '47 entries');
                }));
            },80);true"#.into()).await?;
            let late = wait_and_capture(&page,"main h2","visible",1500,true).await.context("late results heading")?;
            assert!(late.is_none(), "late matches must run the full content check");
            let rendered = crate::page_options::wait_for_content(
                &page, tokio::time::Instant::now() + Duration::from_secs(2), true, true
            ).await;
            assert!(rendered.unwrap().contains("47 entries"));
            evaluate(&page, r#"document.body.innerHTML='<main></main>';setTimeout(()=>{
                const main = document.querySelector('main');
                main.innerHTML = '<h2>Results</h2>';
                requestAnimationFrame(() => main.setAttribute('aria-busy','true'));
            },80);true"#.into()).await?;
            assert!(wait_and_capture(&page,"main h2","visible",1500,true).await.context("late busy state")?.is_none());
            // Reproduce slow display callbacks independently of the host refresh rate.
            evaluate(&page, r#"document.body.innerHTML='<main></main>';
                window.requestAnimationFrame = callback => setTimeout(callback, 55);
                window.cancelAnimationFrame = clearTimeout;
                setTimeout(() => {
                    const main = document.querySelector('main');
                    main.innerHTML = '<h3>Results</h3><p>Pending</p>';
                    requestAnimationFrame(() => requestAnimationFrame(() => {
                        main.lastChild.textContent = 'Complete';
                    }));
                }, 80);true"#.into()).await?;
            assert!(wait_and_capture(&page,"main h3","visible",1500,true).await.context("slow display")?.is_none());
            assert!(page.content().await?.contains("<p>Complete</p>"));
            // A stalled display must leave time for the rest of the crawl.
            evaluate(&page, r#"window.requestAnimationFrame = () => 0;
                setTimeout(() => document.body.innerHTML='<main><h4>Ready</h4></main>', 40);true"#.into()).await?;
            assert!(wait_and_capture(&page,"main h4","visible",1500,true).await.context("stalled display")?.is_none());
            Ok(())
        }.await;
        session.shutdown().await;
        result
    }

    #[tokio::test]
    #[ignore = "requires a working Chrome executable"]
    async fn selector_wait_observes_mutations_layout_and_timeouts() -> Result<()> {
        let options: crate::CrawlOptions = serde_json::from_str(r#"{"timeout":10000}"#)?;
        let mut session = crate::BrowserSession::launch(Duration::from_secs(10), &options).await?;
        let result = async {
            let page = session.browser.new_page("about:blank").await?;
            evaluate(
                &page,
                r#"setTimeout(() => {
                const el = document.createElement('div');
                el.id = 'later';
                el.hidden = true;
                el.textContent = 'ready';
                document.body.append(el);
            }, 50)"#
                    .into(),
            )
            .await?;
            wait_selector_state(&page, "#later", "attached", 2000).await?;
            wait_selector_state(&page, "#later", "hidden", 2000).await?;
            // CSSOM changes do not generate DOM mutations.
            evaluate(
                &page,
                r#"(() => {
                const style = document.createElement('style');
                document.head.append(style);
                setTimeout(() => style.sheet.insertRule('#later {display:block !important}'), 75);
            })()"#
                    .into(),
            )
            .await?;
            wait_selector(&page, "#later", 2000).await?;
            evaluate(
                &page,
                "setTimeout(() => document.getElementById('later').remove(), 50)".into(),
            )
            .await?;
            wait_selector_state(&page, "#later", "detached", 2000).await?;
            // The absent-selector fast path must switch back to watching
            // arbitrary visibility attributes as soon as a match exists.
            evaluate(&page, r#"(() => {
                document.body.innerHTML='<style>[data-private]{display:none}</style><main><p data-private>Record</p></main>';
                const n=document.querySelector('p');
                setTimeout(()=>n.className='record', 20);
                setTimeout(()=>n.id='live', 60);
                setTimeout(()=>n.removeAttribute('data-private'), 100);
                setTimeout(()=>n.setAttribute('data-final','true'), 160);
            })()"#.into()).await?;
            wait_selector(&page, "main > p.record#live", 2000).await?;
            wait_selector(&page, "p[data-final]", 2000).await?;
            let err = wait_selector(&page, "#later", 100).await.unwrap_err();
            assert_eq!(err.to_string(), "Selector wait timed out");
            Ok(())
        }
        .await;
        session.shutdown().await;
        result
    }

    #[test]
    fn matches_reference_action_dispatch() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../tests/actions-contract.json")).unwrap();
        for mut case in cases {
            for field in ["milliseconds", "x", "y"] {
                if let Some(number) = case["expected"][field].as_f64() {
                    case["expected"][field] = json!(number);
                }
            }
            let action: CrawlAction = serde_json::from_value(case["action"].clone()).unwrap();
            assert_eq!(
                plan(&action).unwrap_or(Value::Null),
                case["expected"],
                "{}",
                case["action"]
            );
        }
    }
    #[test]
    fn evaluation_extension_is_explicit() {
        let action =
            serde_json::from_value(json!({"type":"evaluate","expression":"Promise.resolve(42)"}))
                .unwrap();
        assert_eq!(
            plan(&action),
            Some(json!({"method":"evaluate","expression":"Promise.resolve(42)"}))
        );
    }
}

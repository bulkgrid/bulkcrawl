//! Wait for automatic challenge navigation, without solving or clicking CAPTCHAs.
use anyhow::Result;
use chromiumoxide::Page;
use std::time::Duration;

pub async fn wait(
    page: &Page,
    url: &str,
    navigation: &mut crate::navigation::Navigation,
    budget: Duration,
) -> Result<()> {
    let deadline = tokio::time::Instant::now() + budget;
    loop {
        let response = navigation.latest();
        let status = response.map(|r| r.status);
        if matches!(status, Some(401 | 429)) {
            return Ok(());
        }
        // Resolve the current document each time: redirects destroy the old
        // execution context. Checking readyState avoids accepting a new head
        // before the replacement document body has been parsed.
        let snapshot = tokio::time::timeout_at(deadline, crate::actions::evaluate(page,
            "({html:document.documentElement?.outerHTML||'',ready:document.readyState,url:location.href})".into()
        )).await;
        if let Ok(Ok(snapshot)) = snapshot {
            let input = crate::access::AccessResponse {
                content: snapshot["html"].as_str().unwrap_or("").to_owned(),
                status,
                headers: response
                    .and_then(|r| r.headers.inner().as_object())
                    .map(|headers| {
                        headers
                            .iter()
                            .filter_map(|(k, v)| {
                                v.as_str().map(|v| (k.to_ascii_lowercase(), v.to_owned()))
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                redirected_url: snapshot["url"].as_str().map(str::to_owned),
                ..Default::default()
            };
            let blocked = crate::access::detect_access_block(&input, Some(url));
            if !crate::access::is_browser_challenge(blocked.as_ref())
                && snapshot["ready"] != "loading"
            {
                return Ok(());
            }
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Ok(());
        }
        tokio::time::sleep(remaining.min(Duration::from_millis(250))).await;
    }
}

/// Sample only an outstanding, unattended selector wait. A normal page,
/// a changed prompt, or an evaluation error leaves the selector in charge.
pub async fn stalled_verification(page: &Page, selector: &str) {
    tokio::time::sleep(Duration::from_secs(8)).await;
    let expression = format!(
        "{}({})",
        include_str!("page_scripts/manualVerification.js"),
        serde_json::to_string(selector).expect("a string is valid JSON")
    );
    if let Ok(first) = crate::actions::evaluate(page, expression.clone()).await
        && first.is_array()
    {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Ok(second) = crate::actions::evaluate(page, expression).await
            && second == first
        {
            return;
        }
    }
    std::future::pending().await
}

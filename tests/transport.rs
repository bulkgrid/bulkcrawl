use bulkcrawl::api::{CrawlInput, DeepCrawlInput, Error, ExtractInput, MapInput};
use bulkcrawl::{BulkcrawlCloud, SelfHosted};
use serde_json::json;
use std::time::Duration;

#[test]
fn rejects_insecure_origins() {
    for base in [
        "http://example.org",
        "https://a:b@example.org",
        "https://example.org/api",
        "https://example.org/?key=x",
    ] {
        assert!(SelfHosted::new(base, None).is_err());
    }
    assert!(BulkcrawlCloud::new("").is_err());
}

#[tokio::test]
#[ignore = "run with local/tests/rest.py --sdks"]
async fn local_and_hosted_contracts() -> Result<(), Box<dyn std::error::Error>> {
    let site = std::env::var("BULKCRAWL_FIXTURE_URL")?;
    #[cfg(feature = "native")]
    {
        let options = serde_json::from_value(json!({
            "networkPolicy":"local", "httpOnly":true, "useHttp":true, "formats":["markdown"]
        }))?;
        let native = bulkcrawl::crawl_url(&format!("{site}/docs"), &options).await?;
        assert!(native.success);
        assert!(
            native
                .data
                .unwrap()
                .content
                .markdown
                .unwrap()
                .content
                .contains("Inventory")
        );
    }
    let local = SelfHosted::new(
        &std::env::var("BULKCRAWL_TEST_URL")?,
        Some(&std::env::var("BULKCRAWL_API_KEY")?),
    )?;
    assert_eq!(local.health().await?["status"], "ok");
    let url = format!("{site}/docs");
    let opts = json!({"browser":"never","stealth":false});
    let page = local.scrape(&url, opts.clone()).await?;
    assert!(
        page.data.unwrap()["markdown"]["content"]
            .as_str()
            .unwrap()
            .contains("Inventory")
    );
    assert_eq!(local.crawl(&url, 2, 1, opts).await?.pages.len(), 2);
    assert!(matches!(
        local.map(&url, 1, None).await,
        Err(Error::Api { status: 403, .. })
    ));
    let api = BulkcrawlCloud::with_options(
        &site,
        &std::env::var("BULKGRID_API_KEY")?,
        Duration::from_secs(5),
    )?;
    assert_eq!(
        api.crawl(CrawlInput {
            urls: vec![site.clone()],
            ..Default::default()
        })
        .await?
        .id,
        "run"
    );
    assert_eq!(
        api.deep_crawl(DeepCrawlInput {
            url: site.clone(),
            ..Default::default()
        })
        .await?
        .status,
        "pending"
    );
    api.map(MapInput {
        url: site.clone(),
        ..Default::default()
    })
    .await?;
    api.extract(ExtractInput {
        urls: vec![site],
        query: "title".into(),
        schema: json!({"type":"object"}),
        max_retries: None,
    })
    .await?;
    let timeout = Duration::from_millis(100);
    let interval = Duration::from_millis(10);
    for id in ["run", "failed", "cancelled"] {
        assert!(
            api.wait_for_run(id, Duration::from_secs(5), interval)
                .await?
                .finished()
        );
    }
    assert!(matches!(
        api.wait_for_run("pending", timeout, interval).await,
        Err(Error::WaitTimeout)
    ));
    assert_eq!(api.list_results("run", 2, 1).await?.results[0]["id"], "a/b");
    assert_eq!(
        api.get_result_content("run", "a/b", "markdown").await?,
        "# Inventory 🦀"
    );
    assert!(api.cancel_run("run").await?);
    assert!(matches!(api.get_run("bad").await, Err(Error::Response)));
    assert!(matches!(api.get_run("..").await, Err(Error::Invalid(_))));
    assert!(matches!(
        api.get_run("moved").await,
        Err(Error::Api { status: 307, .. })
    ));
    assert!(
        matches!(api.get_run("limited").await,Err(Error::Api{status:429,request_id:Some(id),retry_after:Some(s),..}) if id=="abc" && s=="3")
    );
    Ok(())
}

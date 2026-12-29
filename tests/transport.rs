use bulkcrawl::api::{CrawlInput, DeepCrawlInput, Error, ExtractInput, MapInput};
use bulkcrawl::{BulkCrawl, BulkcrawlCloud, SelfHosted};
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
    assert!(BulkCrawl::cloud("").is_err());
    assert!(BulkCrawl::self_hosted("http://example.org", None).is_err());
}

#[tokio::test]
#[ignore = "run with local/tests/rest.py --sdks"]
async fn local_and_hosted_contracts() -> Result<(), Box<dyn std::error::Error>> {
    let site = std::env::var("BULKCRAWL_FIXTURE_URL")?;
    #[cfg(feature = "native")]
    {
        let client = BulkCrawl::native(bulkcrawl::NetworkPolicy::Local);
        let docs = format!("{site}/docs");
        assert!(
            client
                .scrape(&docs)
                .await?
                .markdown()
                .unwrap()
                .contains("Inventory")
        );
        assert_eq!(client.crawl(&docs, 2, 1).await?.pages.len(), 2);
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
    let rest = BulkCrawl::from(local.clone());
    assert!(
        rest.scrape(&url)
            .await?
            .markdown()
            .unwrap()
            .contains("Inventory")
    );
    assert_eq!(rest.crawl(&url, 2, 1).await?.pages.len(), 2);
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
    let hosted = BulkCrawl::from(api.clone());
    assert_eq!(
        hosted.scrape(&site).await?.markdown(),
        Some("# Inventory 🦀")
    );
    let deep = hosted.crawl(&site, 2, 1).await?;
    assert!(!deep.success);
    assert_eq!(deep.pages[1].error.as_ref().unwrap()["statusCode"], 404);
    assert_eq!(hosted.map(&site, 5, None).await?.links[0].url, site);
    assert_eq!(hosted.crawl(&site, 2, 0).await?.pages.len(), 1);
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

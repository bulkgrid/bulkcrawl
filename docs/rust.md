# Bulkcrawl for Rust

Use `cargo add bulkcrawl` for a registry install. To use the release archive, keep
the bundled core and Chromium driver alongside the library.

```sh
cargo add --path /path/to/bulkcrawl-0.2.3-rust
cargo add serde_json
cargo add tokio --features macros,rt-multi-thread
```

By default the `bulkcrawl` crate includes native crawling and both API clients.
For client-only applications, use `default-features = false, features = ["api"]`
in the dependency declaration. Use `features = ["native"]` with defaults
disabled for native crawling alone. Only native JavaScript rendering requires
a local Chrome or Chromium installation.

## Scrape a page

```rust,no_run
use bulkcrawl::BulkCrawl;

#[tokio::main]
async fn main() -> bulkcrawl::api::Result<()> {
    let client = BulkCrawl::new();
    let page = client.scrape("https://example.com").await?;
    if let Some(markdown) = page.markdown() {
        println!("{markdown}");
    }
    Ok(())
}
```

`BulkCrawl::new()` runs locally. To change where the work runs, replace
the constructor with `BulkCrawl::self_hosted("http://127.0.0.1:8080", None)?`
or `BulkCrawl::cloud(&key)?`. Pass `Some(&key)` for a protected server.
Cloud requests can consume credits. The client waits for the result in all modes.

Use `client.crawl(url, 10, 2).await?.pages` to follow links up to 10 pages
and two levels deep. Use `client.map(url, 50, None).await?.links` to discover
URLs. To request other formats, call `.with_formats(&["markdown", "text"])?`
on the client. The combined client requires the `api` feature. Native-only
builds expose `crawl_url` and `CrawlOptions` for direct access to the engine.

## Advanced server requests and hosted jobs

Use the lower-level clients to supply server-specific options or manage
a cloud job by its run ID.

These calls are independent. The first uses a running self-hosted server.
The second submits a hosted job and can consume credits.

```rust,no_run
use bulkcrawl::{BulkcrawlCloud, SelfHosted, api::CrawlInput};
use serde_json::json;
use std::time::Duration;

#[tokio::main(flavor = "current_thread")]
async fn main() -> bulkcrawl::api::Result<()> {
    let local = SelfHosted::new("http://127.0.0.1:8080", None)?;
    let page = local.scrape("https://example.com", json!({"formats":["markdown"]})).await?;
    println!("{:?}", page.data);

    let cloud = BulkcrawlCloud::from_env()?;
    let run = cloud.crawl(CrawlInput {
        urls: vec!["https://example.com".into()],
        ..Default::default()
    }).await?;
    let done = cloud.wait_for_run(&run.id, Duration::from_secs(120), Duration::from_secs(1)).await?;
    if done.status == "completed" {
        println!("{:?}", cloud.list_results(&run.id, 1, 50).await?);
    }
    Ok(())
}
```

Cloud calls require a Bulkgrid account and can consume credits. Set
`BULKGRID_API_KEY` for `from_env` or pass the key to `BulkcrawlCloud::new`.
Pass a self-hosted server's own key explicitly as `Some(key)`.
Use HTTPS outside loopback. A polling timeout leaves the run active.

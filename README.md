<p align="center">
  <a href="https://bulkgrid.com">
    <img src="docs/assets/bulkgrid-icon.png" alt="Bulkgrid logo" width="112" height="112">
  </a>
</p>

<h1 align="center">Bulkcrawl</h1>

<p align="center"><strong>Bulkcrawl is an ultra fast, memory-efficient and open-source web crawler / scraper for AI agents and data pipelines.</strong></p>
<p align="center">
  Start with one URL, follow links and stream clean Markdown for RAG or structured JSON.<br>
  Keep headings, tables, code blocks and links while filtering out repetitive menus.<br>
  Built in Rust, Bulkcrawl automatically renders JavaScript when needed.<br>
  Use one SDK per language to crawl locally, call your own server or run jobs on Bulkgrid Cloud.
</p>

<p align="center">
  <a href="https://github.com/bulkgrid/bulkcrawl"><img src="https://img.shields.io/github/stars/bulkgrid/bulkcrawl?style=social&amp;label=Star%20Bulkcrawl" alt="Star Bulkcrawl on GitHub"></a>
  <a href="docs/release-notes.md"><img src="https://img.shields.io/badge/version-0.1.0-4f8968" alt="Version 0.1.0"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-4f8968" alt="MIT license"></a>
  <a href="#use-your-language"><img src="https://img.shields.io/badge/SDKs-Rust%20%C2%B7%20Python%20%C2%B7%20Node.js-111111" alt="Rust, Python and Node.js SDKs"></a>
  <a href="https://github.com/bulkgrid/bulkgrid"><img src="https://img.shields.io/github/stars/bulkgrid/bulkgrid?style=social&amp;label=Star%20Bulkgrid" alt="Star Bulkgrid on GitHub"></a>
</p>

<p align="center">
  <a href="#features">Features</a> ·
  <a href="#installation">Installation</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#benchmarks">Benchmarks</a> ·
  <a href="#use-your-language">SDKs</a> ·
  <a href="#rest-api">REST API</a> ·
  <a href="#mcp">MCP</a> ·
  <a href="#documentation">Documentation</a>
</p>

![An emerald rover scans five web pages with articles, code, a photo gallery and a product listing.](docs/assets/bulkcrawl-hero.png)

<p align="center">
  <strong>100,000 pages crawled and converted to Markdown in 1.28&nbsp;seconds.</strong> <a href="#large-crawls">Local HTTP test</a><br>
  <strong>Fastest of 7 crawlers in our JavaScript benchmark, with the lowest peak memory.</strong> <a href="#performance">See results</a><br>
  <strong>Highest average extraction score in all 9&nbsp;rounds on 20&nbsp;live sites.</strong> <a href="#extraction-quality">Compare quality&nbsp;(F1)</a>
</p>

```sh
bulkcrawl scrape https://example.com --markdown
```

Bulkcrawl fetches HTML first and starts Chrome only when needed.
For a search index or an AI agent, save the Markdown alongside the source URL
and page metadata.

## Features

- **Read a page.** Get Markdown, text, links, cleaned HTML or the original HTML.
- **Map and crawl sites.** Find URLs in sitemaps or follow links from a starting page. Set page, depth and path limits.
- **Stream large crawls.** Process each page as it arrives in [Rust](examples/loopback.rs), [Python](examples/stream.py) or [Node.js](examples/stream.cjs). The [local CLI, REST and MCP](docs/release-notes.md#limits) return up to 100 pages per crawl.
- **Render JavaScript.** Let Bulkcrawl [detect when content is ready](docs/extraction.md#waiting-for-dynamic-pages) or wait for a selector.
- **Extract records.** Turn product listings, articles and tables into JSON with rules or an optional model.
- **Control a browser.** Let an agent inspect pages, click, fill forms and take screenshots through [MCP](#mcp).
- **Choose where to run.** Use the CLI, embed the engine, host the [REST API](#rest-api) or submit [Bulkgrid cloud jobs](docs/cloud.md).

<details>
<summary><strong>All features by workflow and interface</strong></summary>

The [native bindings](docs/bindings.md) expose the advanced crawl, browser and
extraction options below. The CLI, REST API and MCP each offer a smaller set
of controls. Local crawling needs no API key. Hosted services, Brave Search
and model providers require their own credentials.

### Discover and prioritize pages

- Map public sitemaps, filter by search text, include subdomains and ignore query parameters.
- Seed a crawl from sitemaps, `llms.txt`, Common Crawl or Brave Search. Check live URLs, read page metadata and rank candidates with BM25.
- Crawl one URL, a list or a site breadth-first. Limit depth, page count and paths. Choose whether to follow external and document links.
- Resolve relative links against redirects and HTML base URLs. [Collect links before cleaning](docs/extraction.md#link-destinations), remove duplicates and track each page's parent and depth.
- Score candidate URLs with callbacks. Use `smartCrawl` to follow a query with keywords or embeddings, set stopping thresholds and save or resume progress.

### Fetch and render

- Use HTTP only, always render in Chrome or let the engine choose. Reuse connections and compatible browser sessions with isolated page state.
- Fetch text with GET or check headers with HEAD. Control redirects, gzip decompression, response size limits and cancellation.
- Set headers, user agent, language, time zone, proxy and timeouts. Detect access blocks and configure stealth or proxy fallback.
- Wait for a selector, navigation event, images or a fixed delay. Process iframes, scroll virtual lists, remove overlays and consent prompts, or block ads and media.
- Run ordered actions, evaluate JavaScript, connect to a managed browser over CDP and register hooks for navigation, cookies, page capture, results and errors.
- Capture viewport or full-page screenshots, PDF, MHTML, network requests, console messages and TLS certificate details. Download supported binary documents for processing elsewhere.

### Clean, extract and prepare data

- Keep headings, lists, tables, code and image descriptions. Select a region or include and exclude tags. Use a site's Markdown version when available.
- Read titles, canonical URLs, authors, dates, headings, language, Open Graph tags and JSON-LD alongside status, response headers, timing and redirect information.
- Extract tables and captions, match patterns with regular expressions or use CSS and XPath schemas for attributes, nested records, lists, defaults and transformations.
- Filter by text density, BM25, embedding similarity or a language model. Extract structured records or tables with a model, or supply a custom extractor.
- Split text by sentence, regular expression, word count or overlapping windows. Get offsets, word counts and token estimates for indexing.
- Normalize URLs, remove tracking parameters, summarize path hierarchies, hash content and build conditional HTTP requests.

### Run and integrate

- Stream results or collect a batch. Control concurrency, memory thresholds, cancellation, robots.txt checks, request spacing and retry backoff.
- Use [JSON or YAML configuration](#configuration), restrict requests to public addresses and build with [REST and MCP independently enabled](docs/local.md#optional-servers).
- **[CLI](docs/local.md#cli)** — Scrape, map or crawl. Write JSON or page Markdown to a file or standard output.
- **[REST](docs/rest.md)** — Serve scrape, crawl and map endpoints with OpenAPI 3.1, health checks, API key authentication, concurrency limits and request timeouts.
- **[MCP](docs/local.md#mcp-setup)** — Scrape, map, crawl and read large results in chunks. Open, inspect and close isolated browser sessions. Navigate, click, type, press keys, scroll, wait and capture screenshots.
- **[Rust, Python and Node.js SDKs](#use-your-language)** — Crawl in your app, call a self-hosted server or submit hosted crawl, deep crawl, map and extraction jobs. Poll, cancel, paginate results and retrieve content.

</details>

## Installation

Download the [CLI for your platform](https://github.com/bulkgrid/bulkcrawl/releases/latest) or build it from source with stable Rust.

```sh
cargo install --locked --path local
bulkcrawl --version
```

For a project-local build, use `cargo build --locked --release -p bulkcrawl-local`
and run `./target/release/bulkcrawl`. The Windows executable is `bulkcrawl.exe`.
Install Chrome or Chromium for rendered pages. Set `BULKCRAWL_CHROME_EXECUTABLE`
if the browser is outside a standard location.

## Quick start

```sh
# Read one page over HTTP and save the Markdown
bulkcrawl scrape https://example.com --browser never --markdown --output page.md

# Discover up to 50 URLs from a site's sitemaps
bulkcrawl map https://docs.rs --limit 50

# Save a section of the Rust Book as JSON
bulkcrawl crawl https://doc.rust-lang.org/book/ \
  --max-pages 10 --max-depth 2 --output pages.json

# Let Bulkcrawl wait for JavaScript rendering
bulkcrawl scrape https://quotes.toscrape.com/js/ \
  --browser always --markdown
```

Use `--browser never` for HTTP only. A crawl honors robots.txt by default.
For single-page scraping, opt in with `--respect-robots-txt`. Set `--crawl-delay-ms`
to enforce a minimum interval between requests to the same origin.

## Benchmarks

### Large crawls

Starting from **one URL**, Bulkcrawl discovered **100,000 unique pages** and
streamed **340 MB of Markdown** at **78,346 pages per second**. Both Rust
libraries fetched and returned every page exactly once in all ten rounds.

| 100,000 local HTTP pages | Links only | Links + Markdown |
| --- | ---: | ---: |
| **Bulkcrawl** | **1.044 s** | **1.276 s** |
| Spider 2.54.10 | 1.261 s | 1.977 s |

These are median times on a 14-core Apple M3 Max running macOS. Both used
16 fetch workers on the same generated site. Spider's visited-URL memory
limit was raised to 150,000 so both crawlers could keep all URLs in memory.
The test includes output checks and excludes Chrome, internet latency and
request delays. The CLI, REST API and MCP cap individual crawls at 100 pages.

[Setup, CPU and peak memory](benchmarks/scale/README.md#large-http-crawls) ·
[Rust example](examples/loopback.rs) ·
[All 40 runs](benchmarks/scale/macos-2026-12-27-memory.json)

**Faster than Spider in all 44 head-to-head benchmarks** on identical HTML
from 26 complex websites, while using less CPU time. On live pages, Bulkcrawl
also scored higher on main-text phrase F1 (95.95% vs. 92.49%).
[See benchmarks →](benchmarks/scale/real/memory.md)

### Performance

**Bulkcrawl rendered 24 pages in 3.30 seconds** without a readiness selector.
It used 214 MiB on average and peaked at 270 MiB, compared with 275 and
313 MiB for Firecrawl Local. Firecrawl Local finished the HTTP batch fastest.

| Crawler | 24 JS | CPU s | Peak MiB | 1 JS | 1 HTTP | 24 HTTP | Browser · Markdown |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | --- |
| **Bulkcrawl** | **3.297** | **3.989** | **270.1** | **0.759** | 0.256 | 0.687 | Chromium · native |
| [Crawl4AI](https://docs.crawl4ai.com/core/deep-crawling/) | 3.947 | 6.719 | 465.8 | 1.755 | 1.026 | 1.643 | Playwright · native |
| [Firecrawl Local](https://github.com/firecrawl/firecrawl/tree/main/apps/local) | 6.110 | 5.782 | 312.9 | 1.433 | 0.264 | **0.434** | Chromium · native |
| [Spider](https://github.com/spider-rs/spider) | 7.508 | 13.124 | 329.6 | 1.259 | **0.252** | 6.392 | Chrome · spider_transformations |
| [Scrapy](https://docs.scrapy.org/en/latest/topics/spiders.html) | 7.694 | 8.299 | 476.4 | 1.520 | 0.765 | 6.828 | scrapy-playwright · markdownify |
| [Crawlee](https://github.com/apify/crawlee) | 8.725 | 8.933 | 458.0 | 2.754 | 1.594 | 7.525 | Playwright · Turndown |
| [Scrapling](https://github.com/D4Vinci/Scrapling) | 34.926 | 10.423 | 638.4 | 1.556 | 0.819 | 2.632 | AsyncStealthySession · native |
| [Colly](https://go-colly.org/docs/examples/basic/) | — | — | — | — | 0.321 | 2.440 | HTTP only · markdownify |

HTTP and JS columns show elapsed seconds for **1 or 24 pages**. CPU time and peak
container memory cover **24 JS pages**. Lower is better. Each cell is the median
of five fresh processes after one warmup, including startup, Markdown conversion
and shutdown. The same synthetic pages ran in Linux ARM64 containers on an Apple
M3 Max with two CPUs, 2 GiB and up to four workers. The first three JS rows
use automatic readiness. The table uses the latest run for each workload
and crawler. Measurement dates, pacing and browser defaults vary by tool.

[Per-trial measurements](benchmarks/comparison/results/performance.csv) ·
[Dates, versions and settings](benchmarks/comparison/README.md#matching-configuration) ·
[How we measured memory](benchmarks/comparison/README.md#resource-accounting)

### Extraction quality

**How much of a live page made it into Markdown?** On December 23, 2026,
three crawlers made 540 visits to the same 20 JavaScript-heavy sites in reused Chromium
sessions. We ran three rounds sequentially and six with up to four requests
in flight. No crawler received a CSS selector. Crawl4AI used
`domcontentloaded` with zero extra delay. Firecrawl Local used its built-in
waits. Bulkcrawl used [automatic readiness](docs/extraction.md#waiting-for-dynamic-pages).

| Requests at once | Crawler | Usable | F1, all visits | F1, shared visits | Recall | Precision |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 1 | Bulkcrawl | **60/60** | **68.42%** | **73.12%** | **84.51%** | **68.53%** |
| 1 | Firecrawl Local | 57/60 | 63.41% | 63.95% | 71.74% | 62.83% |
| 1 | Crawl4AI | 48/60 | 15.27% | 19.18% | 25.60% | 23.63% |
| Up to 4 | Bulkcrawl | **120/120** | **68.35%** | **68.48%** | **76.82%** | **65.11%** |
| Up to 4 | Firecrawl Local | 117/120 | 63.25% | 63.81% | 70.30% | 62.75% |
| Up to 4 | Crawl4AI | 110/120 | 35.88% | 36.58% | 42.78% | 42.89% |

**Recall** measures how many reference phrases survived. **Precision** measures
how much of the output matched the independently rendered reference. **F1**
balances the two. All-visit F1 counts failed visits as zero. The other
scores use shared usable visits and weight each site equally. Usable means
HTTP 200 and nonempty output without a reported error or block. Eight
Bulkcrawl visits returned a verification prompt and scored zero.

Bulkcrawl used less average and peak memory than both alternatives
in the live study. CPU time was lower than Firecrawl Local's and higher than
Crawl4AI's. Results depend on the sites, their current content and the wait settings.

[Scoring and limitations](benchmarks/comparison/live.md) ·
[Headings, links and code](benchmarks/comparison/live.md#markdown-structure) ·
[Visit counts](benchmarks/comparison/results/2026-12-23-automatic-phrases.csv) ·
[Session measurements](benchmarks/comparison/results/2026-12-23-automatic-sessions.csv)

## Use your language

**One package per language, three ways to crawl.** Run the crawler in your
application without an API key, call a Bulkcrawl server with `SelfHosted`, or
submit jobs to Bulkgrid Cloud with `BulkcrawlCloud`. Choose where the work
runs explicitly. Native calls never switch to a paid service.

| Language | Package | Native | Self-hosted REST | Bulkgrid Cloud |
| --- | --- | --- | --- | --- |
| [Rust](docs/rust.md) | `bulkcrawl` | `crawl_url` | `SelfHosted` | `BulkcrawlCloud` |
| [Python](docs/bindings.md#python) | `bulkcrawl` | `bulkcrawl()` | `SelfHosted` | `BulkcrawlCloud` |
| [Node.js / TypeScript](docs/bindings.md#nodejs) | `@bulkgrid/bulkcrawl` | `new bulkcrawl()` | `SelfHosted` | `BulkcrawlCloud` |

| Language | Registry command |
| --- | --- |
| Rust | `cargo add bulkcrawl` |
| Python | `python -m pip install bulkcrawl` |
| Node.js | `npm install @bulkgrid/bulkcrawl` |

If a package is still rolling out, [install the matching release archive](docs/quickstart.md#install-the-sdks).
Only local JavaScript rendering requires Chrome on your machine.
Python also includes `AsyncSelfHosted` and `AsyncBulkcrawlCloud`.

### Rust

Add `bulkcrawl`, `serde_json`
and `tokio` with the `macros` and `rt-multi-thread` features.

```rust
use bulkcrawl::{CrawlOptions, crawl_url};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let options: CrawlOptions = serde_json::from_str(r#"{"formats":["markdown"]}"#)?;
    let page = crawl_url("https://example.com", &options).await?;
    if let Some(error) = page.error {
        return Err(error.message.into());
    }
    if let Some(md) = page.data.and_then(|data| data.content.markdown) {
        println!("{}", md.content);
    }
    Ok(())
}
```

### Python

Install the [Python wheel](docs/quickstart.md#install-the-sdks) with CPython 3.10+.

```python
import asyncio
from bulkcrawl import bulkcrawl

async def main():
    client = bulkcrawl()
    try:
        page = await client.crawlUrl("https://example.com", {"formats": ["markdown"]})
        if not page["success"]:
            raise RuntimeError(page["error"]["message"])
        print(page["data"]["markdown"]["content"])
    finally:
        await client.close()

asyncio.run(main())
```

### Node.js

Install the [Node package](docs/quickstart.md#install-the-sdks) with Node.js 22.18+
or later and save this example as `scrape.cjs`.

```js
const { bulkcrawl } = require('@bulkgrid/bulkcrawl');

async function main() {
  const client = new bulkcrawl();
  try {
    const page = await client.crawlUrl('https://example.com', { formats: ['markdown'] });
    if (!page.success) throw new Error(page.error.message);
    console.log(page.data.markdown.content);
  } finally {
    await client.close();
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
```

For larger jobs, stream pages as they arrive with the [Python](examples/stream.py)
or [Node.js](examples/stream.cjs) examples.

### Use a server from the same package

Start `bulkcrawl serve` to try the self-hosted call. The hosted example requires `BULKGRID_API_KEY` and may consume credits.

```js
import { SelfHosted, BulkcrawlCloud } from '@bulkgrid/bulkcrawl';

const server = new SelfHosted();
const page = await server.scrape({ url: 'https://example.com' });
if (page.success) console.log(page.data.markdown.content);

// Optional hosted job
const cloud = new BulkcrawlCloud();
const run = await cloud.crawl({ urls: ['https://example.com'] });
console.log(run.id);
```

See [client setup and polling](docs/cloud.md) for credentials, cancellation and result pages.

## REST API

Start `bulkcrawl serve` and send a request from another terminal.

```sh
curl -fsS http://127.0.0.1:8080/v1/scrape -H 'Content-Type: application/json' \
  -d '{"url":"https://example.com","options":{"formats":["markdown","links"]}}'
```

The server returns results directly from `/v1/scrape`, `/v1/crawl` and `/v1/map`.
It defaults to loopback and public targets. Set `BULKCRAWL_API_KEY` before
binding outside loopback or allowing private targets. See the [REST guide](docs/rest.md)
and [OpenAPI document](local/src/openapi.json).

## MCP

Launch Bulkcrawl over stdio from your agent's MCP configuration.

```json
{
  "mcpServers": {
    "bulkcrawl": {
      "command": "/absolute/path/to/bulkcrawl",
      "args": ["mcp", "--public-only"]
    }
  }
}
```

Use `scrape`, `crawl` and `map` to gather content, or `result_read` to retrieve
large results in chunks. Interactive sessions support `browser_open`,
`browser_observe`, `browser_action` and `browser_close`. See the [tool reference](docs/local.md).

## Configuration

- **Server builds.** Both servers are compiled in by default. Each runs only
  when explicitly started. For a CLI-only worker, build with
  `cargo build --locked --release -p bulkcrawl-local --no-default-features`.
  Add `--features rest` or `--features mcp` to include one [optional server](docs/local.md#optional-servers).
- **Network access.** CLI and MCP allow private sites by default. Use `--public-only`
  for public websites. Review [security](SECURITY.md) before connecting an agent.
- **Crawler defaults.** Pass `--config crawler.json` or a YAML file. For an HTTP
  proxy, set `PROXY` in the process environment. Bulkcrawl resolves target DNS
  locally. The CLI does not load `.env` automatically.

## Documentation

- [Installation and native packages](docs/quickstart.md) · [Release notes and limits](docs/release-notes.md)
- [CLI and MCP reference](docs/local.md) · [Content extraction and browser reuse](docs/extraction.md)
- [Native bindings](docs/bindings.md) · [REST API](docs/rest.md) · [REST and cloud clients](docs/cloud.md)
- [Benchmark methodology](benchmarks/comparison/README.md) · [Large crawls and streaming](benchmarks/scale/README.md)
- [Contributing and tests](CONTRIBUTING.md) · [Release preparation](docs/releases.md)

## Built by Bulkgrid

Use [Bulkcrawl](#quick-start) for websites and [BulkParse](https://github.com/bulkgrid/bulkparse)
for documents. [Bulkgrid](https://bulkgrid.com) brings both into hosted search and knowledge workflows.

[Star Bulkgrid on GitHub](https://github.com/bulkgrid/bulkgrid) · [MIT license](LICENSE) · [Third-party notices](THIRD_PARTY_NOTICES.md)

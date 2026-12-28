# Crawler performance measurements

The [performance table](../../README.md#performance) uses the latest measured
results for each crawler and workload. The [trial records](results/performance.csv)
contain all 30 cases, with one warmup and five measurements each. They preserve
the original dates, resource usage and content check counts. See the separate
[20-site live study](live.md) for extraction quality and browser reuse.

## Workloads

Each crawler starts from one URL and returns Markdown for either one page
or a 24-page site. The seed links directly to the other 23 pages. Each page
has a heading, 40 paragraphs, a list, a table, code, Unicode and a short banner.
The fixture delays HTML by 25 ms. JavaScript pages initially show a loading
message and fetch the article after 100 ms with a further 25 ms response delay.

Each trial uses a fresh process, container and browser profile on Linux ARM64,
with two CPUs, 2 GiB of RAM, no swap and up to four workers. The fixture
runs separately. Host filesystem caches can be warm. The results describe
short batches, including startup and shutdown. Cloud Run startup and sustained
throughput require separate tests.

## Automatic readiness

On December 23, Bulkcrawl, Firecrawl Local and Crawl4AI rendered the JavaScript
pages without a CSS readiness selector. All three passed the Markdown structure
checks and all 17,625 content checks across 375 measured pages. Chromium was
156.0.8078.149. Crawl4AI used its normal HTML return delay for this fixture.
The live study used zero added delay.

| Pages | Crawler | Wall seconds | CPU seconds | Average MiB | Peak MiB |
| ---: | --- | ---: | ---: | ---: | ---: |
| 1 | Bulkcrawl | 0.759 | 0.764 | 100.3 | 162.0 |
| 1 | Firecrawl Local | 1.433 | 1.715 | 185.8 | 262.0 |
| 1 | Crawl4AI | 1.755 | 2.537 | 138.5 | 343.4 |
| 24 | Bulkcrawl | 3.297 | 3.989 | 213.7 | 270.1 |
| 24 | Firecrawl Local | 6.110 | 5.782 | 275.0 | 312.9 |
| 24 | Crawl4AI | 3.947 | 6.719 | 294.4 | 465.8 |

## Matching configuration

The trials used the same fixture with different pacing and rendering settings.
Firecrawl Local ran as a standalone CLI. All multi-page jobs allowed four
workers and followed links from the seed.

| Crawler | Public interface and Markdown | Normal pacing in bounded crawls |
| --- | --- | --- |
| Bulkcrawl 0.1.0 | CLI, native Markdown, explicit HTTP/browser mode | Random 100–400 ms |
| Firecrawl Local 0.1.1 | Standalone Rust CLI, native Markdown | No added delay unless robots.txt requests one |
| Crawl4AI 0.9.6 | HTTP strategy or Playwright, native Markdown | Random 100–400 ms |
| Spider 2.54.10 | Rust library, spider_transformations 2.39.13 | Fixed 250 ms |
| Crawlee 4.0.1 | CheerioCrawler or PlaywrightCrawler, Turndown 7.2.2 + GFM 1.0.2 | Fixed 250 ms per domain |
| Colly 2.3.0 | Go library, markdownify 1.2.4 in the timed worker | 100 ms plus 0–300 ms random delay per worker |
| Scrapling 0.5.4 | Spider with HTTP/browser sessions, native response.markdown | Fixed 250 ms per domain |
| Scrapy 2.20.0 | HTTP or scrapy-playwright 0.0.48, markdownify 1.2.4 | Fixed 250 ms per domain |

The CSV dates identify the measurement used for each row.

- **December 23** covers static and JavaScript pages for Bulkcrawl and
  Firecrawl Local, plus JavaScript pages for Crawl4AI.
- **December 21** covers static pages for Crawl4AI.
- **December 15** covers the other five crawlers. Scrapy used its HTTP
  implementation for static pages and its Playwright integration for JS.
  Colly ran the HTTP tests only.

## Resource accounting

Exclude rows with `warmup=1`. Group the rest by crawler, mode and page count.
Take the median of each numeric metric independently. Divide bytes by
1,048,576 to get MiB. Empty average memory fields indicate an unmeasured metric.

- Wall time starts at worker launch and includes imports, browser startup,
  fetching, parsing, Markdown conversion, serialization and shutdown.
- CPU seconds measure the change in cgroup v2 CPU usage for the entire
  container, including browser processes and the monitor.
- Peak memory uses cgroup v2 `memory.peak`, including charged file cache.
  Average memory uses a time-weighted mean of `memory.current`.

The public tree contains the measurements and the [offline score calculator](live_scores.py).
To run Bulkcrawl's own performance checks, follow the
[standalone benchmark instructions](../scale/README.md#offline-release-checks).

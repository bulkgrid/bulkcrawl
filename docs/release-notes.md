# Bulkcrawl 0.2.0

Use `BulkCrawl` in Node.js, Python and Rust. Choose native crawling, your
own server or Bulkgrid Cloud once and use `scrape`, `crawl` and `map` in
all three modes. Python also includes `AsyncBulkCrawl`.

The Linux x64 npm addon now targets glibc 2.28, including Amazon Linux 2023.
Sitemap seeding, mapping and HTTP-only crawling run without Chrome. Use
`networkPolicy: 'public'` for untrusted targets. See the
[Next.js and Lambda setup](https://github.com/bulkgrid/bulkcrawl/blob/main/docs/bindings.md#nextjs-on-vercel-and-aws-lambda).

## Upgrading from 0.1.0

**Node.js** — the lowercase alias still works. For new code, replace `import { bulkcrawl }` with `import { BulkCrawl }`
from `@bulkgrid/bulkcrawl` and call `new BulkCrawl()` for native crawling.
Use `new BulkCrawl({ apiUrl })` for a self-hosted server or
`new BulkCrawl({ apiKey })` for Bulkgrid Cloud. The combined client waits
for cloud results. Keep using `BulkcrawlCloud` to manage background jobs.

The native crawler no longer calls Brave Search. If you used `seedSearch` in
Node.js or Python, pass the URLs from your search provider to `crawlMany`.
Remove `search` from `seedOptions.sources`. Supported sources are `sitemap`,
`llms_txt` and `cc` (Common Crawl). The `map` text filter and BM25 ranking
still work on discovered URLs.

## Overview

Run a crawler locally from the command line or REST API, connect an MCP client
over stdio, or use one SDK for your language. Bulkcrawl fetches static
pages over HTTP and can start Chrome for rendered content. Local crawling requires no account.

## Getting started

Choose the archive for your operating system and CPU. Verify the SHA-256
checksum before extracting it. Run `bulkcrawl --version`, then try
`bulkcrawl scrape https://example.com --markdown`. Install Chrome or Chromium
separately for browser rendering. Set `BULKCRAWL_CHROME_EXECUTABLE` if needed.

Use `bulkcrawl crawl` for linked pages, `bulkcrawl map` for URL discovery, and
`bulkcrawl mcp --public-only` for an agent that only needs public websites.
CLI and MCP otherwise allow private sites. Review `SECURITY.md` before connecting
an agent. Run `bulkcrawl serve` for a loopback API restricted to public websites.
The archive includes `docs/rest.md` and `docs/cloud.md` covering setup and
Rust, Python and Node.js clients for local requests and hosted runs.

## SDKs

Rust and Python use `bulkcrawl`. Node.js and TypeScript use `@bulkgrid/bulkcrawl`.
Each package includes the combined client and lower-level interfaces. The
hosted client requires a Bulkgrid account and can consume credits. Use the
Rust source bundle as a Cargo path dependency or install the wheel or npm
archive for your platform. See `docs/quickstart.md` for commands.

## Limits

- Interfaces may change. Sites can still block requests.
- Local crawls return up to 100 pages and use up to four workers. Ordinary
  crawling respects robots.txt by default. Single-page scraping can opt in.
  Parallel requests can arrive in bursts. Set `--crawl-delay-ms` for a
  minimum interval between requests to the same origin.
- Local upstream proxies use HTTP transport. Target DNS resolves locally.
- macOS builds lack Developer ID signing and notarization.

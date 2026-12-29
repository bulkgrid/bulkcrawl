# Bulkcrawl 0.2.1

## Short URLs in sitemap discovery

Bulkcrawl now keeps short paths such as `/ai`, `/go`, `/uk`, `/v1` and `/x/y`
when seeding from sitemaps, `llms.txt` and Common Crawl. The default filter
still skips login pages, robots files and print URLs.

If you set `filterNonsenseUrls: false` to keep short paths, you can remove
that setting after upgrading. The public network policy and explicit path
filters still apply. No API changes are required.

For the combined client and Linux deployment instructions, see the
[0.2.0 release notes](https://github.com/bulkgrid/bulkcrawl/releases/tag/v0.2.0)
and the [Next.js and Lambda setup](https://github.com/bulkgrid/bulkcrawl/blob/v0.2.1/docs/bindings.md#nextjs-on-vercel-and-aws-lambda).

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

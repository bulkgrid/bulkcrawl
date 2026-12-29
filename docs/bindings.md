# Bulkcrawl for Node.js and Python

Scrape one page, crawl a section of a site or discover links with `BulkCrawl`.
The same calls work locally, through your own REST server and on Bulkgrid Cloud.
Native crawling needs no API key. The CLI and MCP server ship separately.

## Node.js

Use Node.js 22.18 or later. Run `npm install @bulkgrid/bulkcrawl` or install
a platform archive with `npm install ./<archive>.tgz`. Save as `scrape.mjs`
and run `node scrape.mjs`.

```js
import { BulkCrawl } from '@bulkgrid/bulkcrawl';

const client = new BulkCrawl();
try {
  const page = await client.scrape('https://example.com');
  if (!page.success) throw new Error(page.error.message);
  console.log(page.data.markdown.content);
} finally {
  await client.close();
}
```

To follow links use `await client.crawl(url, { maxPages: 10, maxDepth: 2 })`.
For URL discovery use `await client.map(url, { limit: 50 })`. The results
contain `pages` and `links` respectively.

For native HTTP errors, check `page.error?.statusCode` in Node.js or
`(page.get("error") or {}).get("statusCode")` in Python. An ordinary HTTP
failure returns `success: false` and `data: null`. A 404 or 410 can be
handled separately from a 5xx response. A connection failure has no HTTP
status. Check `error.code` for `CRAWL_BLOCKED` before handling a page as missing.

## Next.js on Vercel and AWS Lambda

The same `@bulkgrid/bulkcrawl` package contains a Linux x64 addon targeting
glibc 2.28 or newer, including Amazon Linux 2023. Choose x86-64 for Lambda.
Use Node.js 22.18+ on the server. Edge runtimes, Linux arm64 and musl are
unsupported by this native build.

Minimal Linux images need a system CA certificate bundle for the native
HTTP client, including during sitemap discovery. On Debian slim, install
`ca-certificates` in the runtime image. The AWS Lambda Node.js 22 base
image already includes the certificates.

For Next.js, let Node load the native module. Include the Linux binary in
the traced files for the routes that use it. Adjust the route glob if needed.
For a Linux x64 deployment, the exclusions keep the macOS and Windows
binaries out of the server bundle. Omit the exclusions if you also deploy
that build to macOS or Windows.

```js
// next.config.mjs
export default {
  serverExternalPackages: ['@bulkgrid/bulkcrawl'],
  outputFileTracingIncludes: {
    '/api/*': ['./node_modules/@bulkgrid/bulkcrawl/native/linux-x64/bulkcrawl.node'],
  },
  outputFileTracingExcludes: {
    '/*': [
      './node_modules/@bulkgrid/bulkcrawl/native/darwin-*/**/*',
      './node_modules/@bulkgrid/bulkcrawl/native/win32-*/**/*',
    ],
  },
};
```

```js
// app/api/crawl/route.js
import { BulkCrawl } from '@bulkgrid/bulkcrawl';

export const runtime = 'nodejs';

export async function GET() {
  const crawler = new BulkCrawl({ networkPolicy: 'public' });
  try {
    const site = 'https://www.sitemaps.org';
    const { links } = await crawler.map(site, { limit: 10 });
    const page = await crawler.scrape(site, { httpOnly: true });
    return Response.json({ links, markdown: page.data?.markdown?.content });
  } finally {
    await crawler.close();
  }
}
```

Use `await crawler.seedUrls(site, { sources: ['sitemap'], maxUrls: 10 })`
for sitemap seeds with status information. Mapping and sitemap discovery
use HTTP. `httpOnly: true` disables Chrome fallback when fetching pages,
so JavaScript-only content may be missing. To apply it to every native
crawl, set `webCrawler: { httpOnly: true }` in the constructor.

Keep `networkPolicy: 'public'` on clients processing untrusted URLs. It
applies to discovery requests, redirects and DNS results, including nested
sitemaps and live checks. Mapping always uses public addresses. If you
bundle a Lambda function yourself, keep the package external and include
its `native/linux-x64/bulkcrawl.node` file alongside the JavaScript files.

## Python

Use CPython 3.10 or later. Run `python -m pip install bulkcrawl` or install
a downloaded wheel with `python -m pip install ./<archive>.whl`.

```python
from bulkcrawl import BulkCrawl

with BulkCrawl() as client:
    page = client.scrape("https://example.com")
    if page["success"]:
        print(page["data"]["markdown"]["content"])
```

For async applications, use `AsyncBulkCrawl` with the same options.

```python
import asyncio
from bulkcrawl import AsyncBulkCrawl

async def main():
    async with AsyncBulkCrawl() as client:
        url = "https://example.com"
        links = await client.map(url, limit=50)
        result = await client.crawl(url, max_pages=10, max_depth=2)
        print(len(links["links"]), len(result["pages"]))

asyncio.run(main())
```

## Choose where to crawl

Replace the constructor in either example. Start `bulkcrawl serve` for local REST.

| Mode | Node.js | Python |
| --- | --- | --- |
| Native | `new BulkCrawl()` | `BulkCrawl()` |
| Self-hosted | `new BulkCrawl({ apiUrl: 'http://127.0.0.1:8080' })` | `BulkCrawl(api_url="http://127.0.0.1:8080")` |
| Cloud | `new BulkCrawl({ apiKey: process.env.BULKGRID_API_KEY })` | `BulkCrawl(api_key=os.environ["BULKGRID_API_KEY"])` |

In Python, `import os` to read the environment. With a server URL, an optional
key authenticates to that server. The REST clients also read `BULKCRAWL_API_KEY`.
Keep server and Bulkgrid credentials separate. Cloud requests can consume credits.
The client waits up to 120 seconds for the hosted job to finish before retrieving
the requested content. A timeout leaves the job active.

Both native clients fetch HTML over HTTP first. Install Chrome or Chromium
for local JavaScript rendering. Set `BULKCRAWL_CHROME_EXECUTABLE` to choose
the executable. Remote clients do not start a local browser.

## Upgrading from 0.1.0

Node.js now exports `BulkCrawl`. The lowercase `bulkcrawl` alias still works. Keep using `crawlUrl`,
`crawlMany` and `crawlDeep` for advanced native options. Python retains the
lowercase `bulkcrawl` native interface for these operations. The `seedSearch`
method has been removed. Pass URLs from your search provider to `crawlMany`.

The lower-level `SelfHosted` and `BulkcrawlCloud` clients are available for
server health checks and manual job management. See the
[SDK guide](https://github.com/bulkgrid/bulkcrawl/blob/main/docs/cloud.md).

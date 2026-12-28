# Bulkcrawl for Node.js and Python

Each package contains the native Rust crawler, a self-hosted REST client
and a Bulkgrid Cloud client. Choose the file for your
operating system and CPU, and verify its SHA-256 checksum before installing.
The CLI and MCP server ship separately.

## Node.js

Use Node.js 22.18 or later. Run `npm install @bulkgrid/bulkcrawl` for the
registry package or `npm install ./<archive>.tgz` for the platform archive.
Save this example as `scrape.mjs` and run `node scrape.mjs`.

```js
import { bulkcrawl } from '@bulkgrid/bulkcrawl';
const client = new bulkcrawl();
try {
  const page = await client.crawlUrl('https://example.com/', { formats: ['markdown'] });
  if (!page.success) throw new Error(page.error.message);
  console.log(page.data.markdown.content);
} finally {
  await client.close();
}
```

## Python

Use CPython 3.10 or later. Run `python -m pip install bulkcrawl` or install
a downloaded wheel with `python -m pip install ./<archive>.whl`.

```python
import asyncio
from bulkcrawl import bulkcrawl

async def main():
    client = bulkcrawl()
    try:
        page = await client.crawlUrl("https://example.com/", {"formats": ["markdown"]})
        if not page["success"]:
            raise RuntimeError(page["error"]["message"])
        print(page["data"]["markdown"]["content"])
    finally:
        await client.close()

asyncio.run(main())
```

Both clients fetch HTML over HTTP first. Install Chrome or Chromium separately
for pages that need rendering. Set `BULKCRAWL_CHROME_EXECUTABLE` to select an
executable. Use `httpOnly` to disable browser fallback. Set `networkPolicy` to
`public` when requests should be limited to public addresses.

## Use the same install for API calls

```js
import { SelfHosted, BulkcrawlCloud } from '@bulkgrid/bulkcrawl';
const server = new SelfHosted();
console.log(await server.health());
// Requires BULKGRID_API_KEY
const cloud = new BulkcrawlCloud();
```

```python
from bulkcrawl import SelfHosted, BulkcrawlCloud

with SelfHosted() as server:
    print(server.health())
# Requires BULKGRID_API_KEY
with BulkcrawlCloud() as cloud:
    print(cloud.get_run("your-run-id"))
```

Python also exports `AsyncSelfHosted` and `AsyncBulkcrawlCloud`. Start
`bulkcrawl serve` for local REST. The REST clients use `BULKCRAWL_API_KEY`
when set. Hosted jobs may consume credits. Remote clients load independently
of the native engine and do not launch a local browser.

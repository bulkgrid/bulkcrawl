# Rust, Python and Node.js SDKs

Install one package for your language. The [quick start](quickstart.md#install-the-sdks)
covers registry and archive installs. Use `BulkCrawl` for completed results
in all three modes. Choose the destination at construction time. A client
never switches services on failure.

| Language | Native | Self-hosted | Bulkgrid Cloud |
| --- | --- | --- | --- |
| [Node.js](bindings.md#nodejs) | `new BulkCrawl()` | `new BulkCrawl({ apiUrl })` | `new BulkCrawl({ apiKey })` |
| [Python](bindings.md#python) | `BulkCrawl()` | `BulkCrawl(api_url=url)` | `BulkCrawl(api_key=key)` |
| [Rust](rust.md) | `BulkCrawl::new()` | `BulkCrawl::self_hosted(url, None)?` | `BulkCrawl::cloud(key)?` |

`scrape` returns one page, `crawl` returns a result with `pages` and `map`
returns a result with `links`. A Cloud call submits a job, waits up to 120
seconds for completion and fetches the requested results. Hosted calls can
consume credits. For background jobs, use the lower-level clients below.

Python also exports `AsyncBulkCrawl`. Rust enables `native` and `api` by
default. Select just `api` with defaults disabled for remote calls without
the native engine. Remote calls require no local browser.

## Self-hosted

Start `bulkcrawl serve`. Use the server URL and its own optional key.
Node.js and Python read `BULKCRAWL_API_KEY` for server requests when no key
is supplied. In Rust, pass `Some(key)` to `BulkCrawl::self_hosted`.

```python
from bulkcrawl import BulkCrawl

with BulkCrawl(api_url="http://127.0.0.1:8080") as client:
    page = client.scrape("https://example.com")
    if page["success"]:
        print(page["data"]["markdown"]["content"])
```

For server-specific options and health checks, use `SelfHosted` or Python's
`AsyncSelfHosted`. See the [REST guide](rest.md).

## Hosted runs

Use `BulkcrawlCloud` (or `AsyncBulkcrawlCloud` in async Python) to keep track
of a run ID, resume polling or cancel a job. Set `BULKGRID_API_KEY` in your application environment. The default origin
is `https://bulkgrid.com`. Hosted runs can consume credits. Keep the key
server-side. Use a separate key for your own Bulkcrawl server.

```js
import { BulkcrawlCloud } from '@bulkgrid/bulkcrawl';

const cloud = new BulkcrawlCloud();
const run = await cloud.crawl({ urls: ['https://example.com'] });
console.log(run.id);
const done = await cloud.waitForRun(run.id);
if (done.status === 'completed') {
  const page = await cloud.listResults(run.id, { page: 1, limit: 50 });
  for (const result of page.results) {
    console.log(await cloud.getResultContent(run.id, result.id));
  }
}
```

| Operation | Python and Rust | Node.js |
| --- | --- | --- |
| Fetch a list of URLs | `crawl` | `crawl` |
| Follow links from one URL | `deep_crawl` | `deepCrawl` |
| Discover URLs | `map` | `map` |
| Extract data using a query and schema | `extract` | `extract` |
| Check a run or resume polling | `get_run`, `wait_for_run` | `getRun`, `waitForRun` |
| Read a result page or its content | `list_results`, `get_result_content` | `listResults`, `getResultContent` |
| Request cancellation | `cancel_run` | `cancelRun` |

Save the run ID before polling. A wait ends on `completed`, `failed` or
`cancelled`. Check the returned status before reading results. Timing out
or aborting the wait leaves the remote run active. Resume with its ID or
request cancellation. A hosted crawl takes `urls`, while a deep crawl takes
`url` and optional `config` such as `{"maxPages":10,"maxDepth":2}`.

Use an HTTPS origin without a path for remote endpoints. Loopback HTTP is
supported for development. The clients send `X-API-Key`, reject redirects
and leave retries to the caller. Check HTTP status, request ID and retry
headers on API errors before retrying. Repeating a submission can create a
second job. Python uses seconds, Node uses milliseconds and Rust uses
`std::time::Duration`.

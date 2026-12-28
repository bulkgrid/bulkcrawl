# Rust, Python and Node.js SDKs

Install one package for your language. The [quick start](quickstart.md#install-the-sdks)
covers registry and archive installs. Each SDK includes the native crawler,
`SelfHosted` for direct requests to a [Bulkcrawl server](rest.md), and
`BulkcrawlCloud` for asynchronous hosted jobs. The clients never switch services.
Remote clients need no browser on the caller's machine.

| Language | Native | Self-hosted and hosted clients |
| --- | --- | --- |
| Rust | `bulkcrawl::crawl_url` | `use bulkcrawl::{SelfHosted, BulkcrawlCloud};` |
| Python | `from bulkcrawl import bulkcrawl` | `from bulkcrawl import SelfHosted, BulkcrawlCloud` |
| Node.js | `import { bulkcrawl } from '@bulkgrid/bulkcrawl'` | `import { SelfHosted, BulkcrawlCloud } from '@bulkgrid/bulkcrawl'` |

The Rust crate enables `native` and `api` by default. Rust client programs can
disable defaults and select just `api` to omit the browser and crawler libraries.
Python also exports `AsyncSelfHosted` and `AsyncBulkcrawlCloud` as async context
managers. Node exports the REST result types `RestCrawlResult` and `RestMapResult`
alongside the native `CrawlResult` and `MapResult`. In Rust, the native result is
`bulkcrawl::CrawlResult` and the REST result is `bulkcrawl::api::CrawlResult`.

## Self-hosted

Start `bulkcrawl serve`. Python and Node default to `http://127.0.0.1:8080`
and read `BULKCRAWL_API_KEY` when set. In Rust, pass the origin and an
optional key to `SelfHosted::new`. For example, to read a local server
from Python, use

```python
from bulkcrawl import SelfHosted

with SelfHosted() as client:
    page = client.scrape({"url": "https://example.com", "options": {"formats": ["markdown"]}})
    if page["success"]:
        print(page["data"]["markdown"]["content"])
    else:
        print(page["error"])
```

## Hosted runs

Set `BULKGRID_API_KEY` in your application environment. The default origin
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

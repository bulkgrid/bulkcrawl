# Bulkcrawl local

The local executable provides a CLI, an optional [REST API](rest.md) and an
optional MCP server over stdio. All three use the same Rust engine as the Node
and Python bindings. Local use requires no Bulkgrid account, Node.js or Python
runtime. Install Chrome or Chromium for rendering and interactive browser tools.

## Build and install

From the repository root:

```sh
cargo build --locked --release -p bulkcrawl-local
./target/release/bulkcrawl --help
```

Alternatively, install the executable into Cargo's bin directory:

```sh
cargo install --locked --path local
bulkcrawl --version
```

On Windows the executable is `bulkcrawl.exe`. Set
`BULKCRAWL_CHROME_EXECUTABLE` if Chrome is not found automatically. The local
package is a separate workspace member. Ordinary `cargo build --release`,
`cargo build -p bulkcrawl-node` and `cargo build -p bulkcrawl-python` exclude
the local CLI and both servers.

## Optional servers

The `bulkcrawl-local` package enables `mcp` and `rest` by default. Choose a
build from the table. The flags also work with `cargo install --locked --path local`.

| Included interfaces | Build command |
| --- | --- |
| CLI only | `cargo build --locked --release -p bulkcrawl-local --no-default-features` |
| CLI and REST | `cargo build --locked --release -p bulkcrawl-local --no-default-features --features rest` |
| CLI and MCP | `cargo build --locked --release -p bulkcrawl-local --no-default-features --features mcp` |
| CLI, REST and MCP | `cargo build --locked --release -p bulkcrawl-local` |

Cargo features are additive. Keep `--no-default-features` when selecting a
single server. Each build writes the same executable path. Check
`./target/release/bulkcrawl --help` before deploying. Disabled commands are
absent from help and rejected by the parser.

All builds support `scrape`, `crawl` and `map`, including Chrome rendering for
scrapes and crawls. The `mcp` feature adds `bulkcrawl mcp` and persistent
interactive browser sessions. The `rest` feature adds `bulkcrawl serve` and
the embedded OpenAPI document. Each server starts only on its own command.

## CLI

```sh
bulkcrawl scrape https://example.com --markdown
bulkcrawl scrape https://example.com --markdown --output page.md
bulkcrawl scrape https://example.com --browser never --formats text,links
bulkcrawl scrape https://example.com --browser always --stealth --languages sv-SE,sv --timezone Europe/Stockholm
bulkcrawl map https://example.com --limit 100
bulkcrawl crawl https://example.com/docs --max-pages 20 --max-depth 2 --output pages.json
```

JSON is the default output. `scrape --markdown` outputs only Markdown.
`--browser auto` is the default: HTTP first, then Chrome when needed. `always`
forces Chrome and `never` prevents browser startup. `--stealth` enables stealth;
`--stealth=false` disables it; omission preserves automatic fallback.

`crawl` follows links within the starting path and host. It returns at most
`--max-pages` results, including failures (1–100, default 20), at depth 0–10
(default 2). Concurrent requests may finish while that limit is reached.
Results are bounded to 64 MiB. `map` uses public-network sitemap discovery and
returns at most 5,000 URLs; it does not use a browser or browser proxy settings.
The existing link extractor omits plain `localhost` and loopback-IP links.

Exit codes: 0 for success, 1 for an operation failure (including partial crawl
failures), 2 for invalid command syntax, 130 for interruption. Diagnostics go
to stderr. Ctrl-C cancels work and closes the idle browser.

## Configuration

`--config path/to/crawler.yaml` works with every command, including `mcp`.
It uses the same JSON/YAML configuration as the bindings. Command options
override file defaults. For example:

```yaml
timeout: 30000
location:
  languages: [sv-SE, sv, en]
  timezone: Europe/Stockholm
webCrawler:
  blockMedia: true
```

`PROXY` uses the existing environment format documented in
[the quickstart](quickstart.md#proxy-environment-variable). The executable does
not load `.env` files automatically. Keep credentials in process configuration
or a private config file. Language and timezone remain explicit settings and
are not inferred from the proxy IP.

## MCP setup

Configure an MCP client with the absolute path to the executable:

```json
{
  "mcpServers": {
    "bulkcrawl": {
      "command": "/absolute/path/to/bulkcrawl",
      "args": ["mcp"]
    }
  }
}
```

To use a configuration file, set `args` to
`["--config", "/absolute/path/to/crawler.yaml", "mcp"]`. This command is a stdio
server launched by the client, not an HTTP endpoint. It writes only MCP messages
to stdout. No client configuration is modified automatically.

| Tool | Purpose |
| --- | --- |
| `scrape` | Read one URL; optional browser, formats, locale and timing settings. |
| `map` | Discover URLs through public sitemaps. |
| `crawl` | Crawl a bounded site section. |
| `result_read` | Retrieve large results in UTF-8 JSON chunks. |
| `browser_open` | Open an isolated session; return its ID and page snapshot. |
| `browser_observe` | Read visible text and CSS selectors, or capture a viewport JPEG. |
| `browser_action` | Navigate, click, fill, press a key, scroll, or wait for a selector. |
| `browser_close` | Release the session and its Chrome process. |

For example, call `browser_open` with `{"url":"https://example.com"}`, then
`browser_action` with
`{"sessionId":"browser-1","action":{"type":"click","selector":"a"}}`.
Use the selectors returned by the snapshot rather than guessing them. Call
`browser_observe` again after asynchronous page updates.

Interactive sessions preserve cookies and storage across calls, and isolate
them from other sessions. Each session owns a Chrome process. They use stealth
by default and select the configured proxy at opening time, retaining that
route for the session. This differs from a crawl's direct-first fallback;
switching profiles or proxies mid-session would lose page state. Explicit
`options.stealth: false` disables stealth. Existing user browser profiles are
not attached. The browser sandbox stays enabled.

The server allows four sessions, expires them after ten idle minutes, and
closes them on EOF or termination. Cancelling or failing a browser action
closes that session, since its page state may be uncertain. Up to four independent read-only browser scrapes can run concurrently
on one MCP server when the client sends overlapping requests with
`browser: "always"` and `stealth: false`. Compatible
calls share Chromium and use separate disposable contexts. HTTP-first and
stealth scrapes, proxy configurations, robots or crawl delays and interactive
operations remain serialized. Result chunks can be read during independent
scrapes. Responses may finish out of order, so match each reply by its JSON-RPC
request ID. Cancellation and protocol messages remain responsive. Snapshots
include up to 20,000 characters and 200 visible controls from the main frame;
iframe/shadow-root targeting and popup/tab switching are not exposed yet.

Results larger than 24,000 UTF-8 bytes return a result ID and first JSON chunk.
Use `result_read` with each `nextOffset` until it is null, then concatenate the
chunks. The last 16 large results are held in memory, up to 64 MiB total, and
are discarded when the process ends. Screenshots are returned as MCP images.

This local interface runs with the invoking user's network access. Crawl and
interactive tools can reach private HTTP sites, and browser actions can submit
forms. Connect it to trusted local MCP clients; it is not a network-isolated
hosted endpoint. Page content is untrusted data, not instructions to the agent.

## Verify and package

```sh
cargo test --locked -p bulkcrawl-local
cargo build --locked -p bulkcrawl-local
python3 local/tests/integration.py
python3 local/tests/integration.py --browser
python3 scripts/local-package-check.py
```

The integration suite uses loopback fixtures, including an explicit local
proxy for deep traversal. The browser option additionally checks actions,
session isolation, screenshots, locale, cancellation and process cleanup.
The packaging command creates a host-specific archive in `dist` with the
executable, documentation and dependency notices; it does not publish it.

## Robots and request spacing

`crawl` respects robots.txt by default. `scrape` fetches the explicitly requested
page unless you pass `--respect-robots-txt`. Use `--respect-robots-txt=false` for
an explicit override, or set `respectRobotsTxt` in a JSON/YAML config. Requests
that enable robots use `Bulkcrawl/0.1` unless a user agent is configured.

Robots documents are fetched from the exact URL origin, including its port,
and cached within a crawl for 15 minutes. HTTP redirects and browser document
requests are checked before fetching. A missing robots document (ordinary 4xx)
permits crawling; 429, server errors and transport failures fail closed. Rules
use longest-match precedence with allow winning ties. Crawl-delay is honored
up to 60 seconds; a larger delay refuses the request rather than ignoring it.

`--crawl-delay-ms 500` / `options.crawlDelayMs` sets minimum per-origin request
spacing. The effective delay is at least the robots crawl-delay. Waiting counts
against the page request budget and is cancellable. Adaptive pacing may add
further delay. The local crawler runs up to four workers and limits
returned pages to 100. Its controls are independent of hosted service quotas.

Normal per-domain pacing defaults to a random **100–400 ms**, matching
Crawl4AI 0.9.6's automatically created dispatcher. Override it with
`--pacing-min-ms` and `--pacing-max-ms`, or `pacingMinMs` / `pacingMaxMs` in
config, SDK options, or MCP page options. Both values must be integers with
`0 <= min <= max <= 60000`. The first request is immediate. For parallel
crawls, queued URLs on the same domain and level can share one randomized
wait. Each wait covers up to eight times the worker count, capped at 32 URLs.
The worker limit still applies. On fast sites the resulting requests can
arrive close together. Use `--crawl-delay-ms` for a minimum gap between
requests. A single worker and fallback attempts wait separately.

Setting both values to zero disables ordinary randomized waits. Robots delays
and `crawlDelayMs` still apply. HTTP 429/503 responses increase the adaptive
delay with exponential backoff and jitter, capped at 60 seconds. Three
consecutive rate-limit responses increase the delay; a fourth reports
rate-limit exhaustion. This counter does not automatically retry the same URL.
Backoff still operates when normal pacing is zero. A 429 or 503 cancels
unused admissions for that domain. Sleeping workers recheck the backoff
deadline before starting. Pacing and backoff state are shared across levels
of one deep crawl, and each new level starts a fresh queue.

```sh
bulkcrawl crawl https://example.com --max-pages 20 --crawl-delay-ms 500
bulkcrawl scrape https://example.com --respect-robots-txt --markdown
bulkcrawl crawl https://example.com --pacing-min-ms 100 --pacing-max-ms 400
```

Robots enforcement applies to automated crawl requests. Interactive browser
sessions are user-directed; browser clicks are not a robots-aware site crawl.

## Local network policy

Every local crawl/browser session enables the connection guard. Default local
mode allows localhost and private websites, but denies link-local and known
cloud-metadata targets. `--public-only` also denies private, loopback and other
non-public addresses. It is an operator setting, not an MCP tool argument:

```sh
bulkcrawl scrape https://example.com --public-only --markdown
bulkcrawl mcp --public-only
```

The checks cover DNS answers, redirects, browser subresources and WebSockets.
Direct HTTP requests reuse connections within the same network policy. New
connections use the validated IPs returned by the resolver. Browser requests
and crawls with an upstream proxy go through a local relay that checks the
destination. Upstream proxies must use HTTP transport and can use authentication.
Origin DNS is resolved locally, even when forwarding through a proxy. The
operator's public-only setting cannot be weakened by a tool call or config file.
Externally managed Chrome is not supported with the local guard. Mapping already
uses a public-address-only HTTP transport. See [security details](../SECURITY.md).

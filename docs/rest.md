# Self-hosted REST API

Build the [local executable](quickstart.md) and start it in a terminal.
For a deployment with only the CLI and REST API, use
`cargo build --locked --release -p bulkcrawl-local --no-default-features --features rest`.

```sh
./target/release/bulkcrawl serve
```

The listener defaults to `127.0.0.1:8080` and public websites. No Bulkgrid
account is required. Startup and health checks leave Chrome stopped. Install
Chrome or Chromium on the server for JavaScript rendering. Use
`BULKCRAWL_CHROME_EXECUTABLE` to select its executable.

## Try a request

```sh
base=http://127.0.0.1:8080
curl -fsS "$base/health"
curl -fsS "$base/v1/scrape" -H 'Content-Type: application/json' \
  -d '{"url":"https://example.com","options":{"formats":["markdown","links"]}}'
curl -fsS "$base/v1/crawl" -H 'Content-Type: application/json' \
  -d '{"url":"https://example.com","maxPages":5,"maxDepth":1}'
curl -fsS "$base/v1/map" -H 'Content-Type: application/json' \
  -d '{"url":"https://example.com","limit":50,"search":"docs"}'
```

Results arrive in the same response. Use [the SDKs](cloud.md) for a client
in Rust, Python or Node.js. The server keeps no run history or persistent queue.

| Route | Request and response |
| --- | --- |
| `GET /health` | Returns `{"status":"ok"}` without authentication. |
| `GET /openapi.json` | OpenAPI 3.1 document with fields, limits and result schemas. |
| `POST /v1/scrape` | Send `url` and optional `options`. Read `success` before accessing `data.markdown.content`. |
| `POST /v1/crawl` | Follow links under the starting path. `maxPages` defaults to 20 (1–100), `maxDepth` to 2 (0–10). Inspect each entry in `pages` for partial failures. |
| `POST /v1/map` | Discover public URLs. `limit` defaults to 100 (1–5000). Optional `search` filters links. Returns `links` and may include `warnings`. |

For a rendered page set `options.browser` to `"always"` and optionally
`waitForSelector` to a CSS selector. The default `"auto"` uses HTTP first.
`"never"` requests HTTP only. The per-page `options.timeout` uses milliseconds
(1–150000). `formats` accepts `markdown`, `text`, `cleanHtml`, `rawHtml` and
`links`. A crawl respects robots.txt by default. Set `respectRobotsTxt` to
`true` to opt in on a scrape. Configure `crawlDelayMs` for a minimum interval
between requests to the same origin. Unknown fields are rejected.

## Access and deployment

Set `BULKCRAWL_API_KEY` in the server environment to a high-entropy secret
containing visible ASCII without spaces. Send exactly one `X-API-Key` or
`Authorization: Bearer` header on all routes except health. For example,
after setting the key on both sides, fetch the specification with

```sh
curl -fsS -H "X-API-Key: $BULKCRAWL_API_KEY" "$base/openapi.json"
```

A key is required for a non-loopback listener such as
`bulkcrawl serve --bind 0.0.0.0:8080` and for `--allow-private`. The latter
allows private targets for scrape and crawl where permitted by server policy.
Map always uses public sites. Keep private access disabled unless the clients
are trusted to reach that network.

Use a TLS reverse proxy for remote access. The listener speaks plaintext
HTTP/1.1. Limit access and outbound traffic at the network boundary, and keep
server configuration free of credentials that could be sent to arbitrary
targets. Browser requests with an `Origin` header are rejected on protected
routes. The API exposes no interactive browser controls. See [security](../SECURITY.md).

## Resource limits and errors

- `--max-concurrency` defaults to 2 and accepts 1–16. Each scrape or map
  occupies one slot. A multi-page crawl reserves all slots and uses up to
  four workers, bounded by the configured concurrency. Excess work receives
  HTTP 429 with `Retry-After: 1`.
- `--request-timeout-ms` defaults to 180000 and accepts 1–900000. It covers
  all pages of one operation. Allow extra time for cancellation and transport
  in the client and reverse proxy.
- Use uncompressed `application/json` up to 64 KiB. Header and body reads
  each have a 10-second budget. Collected page JSON is limited to 64 MiB.
  Reduce formats or page count for large sites.
- A handled page failure can return HTTP 200 with `success: false` and an
  `error` object. HTTP errors carry `code` and `error` strings. Check
  `X-Request-Id` when diagnosing a request. Common statuses include 400 for
  invalid inputs, 401 for a key failure, 403 for policy, 413 for a large
  request, 415 for media type, 502 for an operation failure and 504 for
  the server deadline.

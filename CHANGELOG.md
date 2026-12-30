# Changelog

## 0.2.3

- Keep names and timestamps together in Markdown when a separator connects
  them in a byline. Preserve explicit line breaks, paragraphs and lists.
- Render full-width descriptions and labelled fields in headerless layout
  tables as Markdown paragraphs and lists. Separate images from adjacent
  text that repeats their label.
- Omit open, single-action modal prompts outside the main document from
  cleaned content.

## 0.2.2

- Preserve numeric `error.statusCode` for HTTP failures in single, batch
  and streaming crawls. The page body stays omitted (`data: null`). Errors
  without an HTTP response still omit the status.

## 0.2.1

- Keep short paths such as `/ai`, `/go`, `/uk` and `/v1` during URL seeding
  with the default filters enabled.

## 0.2.0

- Target glibc 2.28 for the Linux x64 npm addon and expose its path to
  Next.js file tracing. Check the installed package on AWS Lambda Node.js 22.
- Enforce the public network policy on discovery, including robots, nested
  sitemaps, redirects and parallel metadata checks. Keep explicit origin
  ports when probing for sitemaps.
- Preserve the per-origin crawl delay when a waiting worker wakes up late.

- Added `BulkCrawl` for Rust, Python and Node.js and `AsyncBulkCrawl` for
  Python. Choose native, self-hosted or Cloud once, then use `scrape`, `crawl`
  and `map` for completed results.
- Use `BulkCrawl` in Node.js. The lowercase `bulkcrawl` export remains an alias
  for compatibility. The package is still `@bulkgrid/bulkcrawl`.

- Removed Brave Search seeding from the native crawler, including `seedSearch`
  in Node.js and Python and `discovery::seed_search_json` in Rust. Pass URLs
  from your search provider to `crawlMany`, or discover URLs with `sitemap`,
  `llms_txt` or `cc`. Unsupported seed sources now fail before a deep crawl starts.

## 0.1.0

- Install one SDK per language for native crawling, self-hosted REST and
  Bulkgrid Cloud. The clients now share the native package's entry point.
  Rust enables `native` and `api` by default. Python and Node.js load the
  native engine on demand.

- Check HTTP throughput, CPU time, memory growth, browser startup and
  extraction quality on local fixtures before preparing release drafts.
- Refresh the locked Serde and pin-project-lite patch versions and their
  bundled license files.

- Negotiate HTTP/2 for direct HTTPS requests, share compressed buffers with
  the decoder and reduce memory use on large HTML documents. The low-level
  `bulkcrawl-core::content::Node` now uses compact field types for names,
  text, attributes and children. Serialized crawl outputs are unchanged.

- Read HTTP links and metadata without a full DOM when possible. Reduce
  memory use during HTML parsing, cleaning and Markdown conversion.
- Preserve inline SVG diagram labels in Markdown and plain text, including
  multi-label figures inside collapsed controls.

- Resolve relative links and media against the final document URL and the
  first HTML `<base href>`. Preserve canonical URLs as metadata. Deep crawls
  collect destinations before cleaning the reading copy.

- Skip link-heavy menus and interactive preference panels during cleaning.
  Keep image descriptions in place of inline data payloads and avoid
  repeating empty links as URL labels in Markdown.
- Check for stable reading text during background requests and decorative
  DOM updates. Preserve the longer wait for sparse or busy regions.

- Wait for JavaScript data and rendering on browser text reads without
  page-specific selectors. Bound the wait for long-running requests and
  reduce compilation work on short, pooled reads.

- Reduce average and peak Chromium memory for repeated text extraction.
  Keep the CSS viewport and animation frames intact and preserve full
  resolution for screenshots, PDF generation and interactions.

- Allow independent `mcp` and `rest` Cargo features in `bulkcrawl-local`.
  Both remain enabled by default. Use `--no-default-features` for CLI-only builds.

- Add `bulkcrawl serve` with synchronous scrape, crawl and map endpoints,
  authentication, public-target defaults, deadlines and an OpenAPI document.
- Add Rust, Python and Node.js clients for self-hosted requests and hosted
  Bulkgrid runs. Test the packaged clients and browser API in GitHub Actions.

- Let up to four independent read-only MCP browser scrapes run together.
  Stateful tools stay exclusive and requests can be cancelled separately.
- Prepare an extra tab only with `BULKCRAWL_PREPARE_TAB=1`. Reusing
  a browser no longer opens an extra renderer by default.

- Share Chromium across compatible, overlapping reads on one client.
  Keep a separate context per request and suspend spare tab preparation
  during overlap. Skip unused DevTools diagnostics on plain read targets.
- Give late selector matches up to two animation frames before checking
  content readiness, with a 50 ms limit for background tabs.
- Bound Chromium process memory growth on long batches by replacing the
  owned browser after 384 eligible visits, once active work finishes.
- Combine selector detection and HTML capture for already visible targets
  on loaded pages. Check readiness separately for late matches and skip
  unrelated attribute changes while waiting for literal HTML selectors.
- Wait briefly for a labelled fieldset with a template placeholder to
  populate alongside related choice groups.
- Close idle prepared tabs after two seconds and release them during
  memory-intensive renders. Preserve network payloads for telemetry.
- Check prepared tabs during checkout, move repeated tab preparation
  earlier and keep subresource events out of document response queues.
- Avoid redundant selector queries while pages hydrate. Report persistent
  manual verification prompts as failed selector waits on unattended reads.
- Overlap setup of one isolated blank tab with a repeated browser scrape.
  Keep page timers, readiness checks and network policy intact.
- Recheck a pending component during JavaScript renders and rescan for
  replacements before capture. Close single-use contexts while processing
  captured HTML on ordinary reads.
- Retain compact linked disclosure records, separate type badges from
  focusable labels, and exclude hidden overlays from cleaned content.
- Batch queued Chrome protocol messages and overlap independent setup and
  cleanup commands. Extend clean same-origin tab reuse within one crawl.
- Share simultaneous DNS lookups within a guarded relay.
- Share main-frame response tracking through navigation, redirects and
  capture. Observe selector size changes and CSS transitions. Overlap
  independent reset operations before reusing a tab.
- Reuse the owned DOM for cleaning and Markdown conversion. Preserve
  descriptive alternatives in prompted lists and omit closed dialogs,
  hidden forms and separate site banners from cleaned output.
- Add a local streaming benchmark for concurrent HTTP and browser crawls.
- Recheck pending content on DOM changes with a timer for CSS transitions.
  Give selected panels and groups of loading skeletons more time to render.
  Check for tables whose rows load independently of other tables.
  Ignore status icons inside labelled controls when checking for empty content.
  Avoid retaining detached placeholders or a spare Chromium renderer.
  Return unused heap pages between local MCP crawls on Linux with glibc.
- Overlap guarded HTTPS connection setup with tab creation on eligible
  single visits and try a second checked address when the first stalls.
  Skip collapsed loading bars, bound follow-up refresh waits after readable
  content appears and wait for groups of empty code examples or cards to
  render. Check for partial grids and pending components at first paint
  when no fixed wait is requested. Capture ordinary pages in the same browser call and avoid copying
  the entire HTML document during parsing.
- Wait briefly for visible loading indicators during browser extraction.
- Separate adjacent options, keep descriptive result cards and document
  pagination, and list linked code symbols after the Markdown body.
- Preserve structured records embedded in buttons, document outlines and
  section labels. Explicit tag filters still take priority.
- Render plain and highlighted code examples as fenced Markdown and improve
  the labels of linked headings and cards.
- Overlap ordinary pacing waits for bounded groups of queued pages on a
  domain. Requests can arrive closer together. Robots and configured minimum
  spacing still apply, and waiting workers recheck 429/503 backoff.
- React to selector changes in the page, skip unnecessary browser protocol
  calls and avoid scanning the whole queue for each new URL.
- Reuse cleaned browser contexts across crawl levels and avoid preloading
  Chrome suggestion popups. Integration tests check isolation and fallback.
- Standalone source exports include the Node test suite, verify package
  versions and provide a file manifest. All local packages include checksums.
- Default adaptive pacing now matches Crawl4AI's 100–400 ms range; CLI, MCP,
  config and SDK options can override it. Robots delays and 429/503 backoff
  remain enforced independently of ordinary pacing.
- Rust crawler with HTTP-first fetching, browser rendering, Markdown output,
  proxy/stealth fallback, Node.js and Python bindings.
- Local scrape, crawl and map commands; stdio MCP and persistent interactive
  browser sessions.
- Robots.txt enforcement for ordinary crawls and redirects, per-origin policy
  caching, and configurable request spacing.
- Local transport guard with optional public-only access, checked DNS addresses,
  HTTP proxy forwarding and browser network restrictions.
- Standalone source export, native release archives, SHA-256 checksums, and
  install/browser validation in the release workflow.

See `docs/local.md` for limits and `docs/releases.md` for the
release process and the distinction between local checks and CI target results.

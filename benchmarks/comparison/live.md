# Automatic readiness on live JavaScript pages

On December 23, 2026 we tested Bulkcrawl 0.1.0, Firecrawl Local 0.1.1 and
Crawl4AI 0.9.6 on 20 public pages. **No crawler received a CSS selector.**
The sample includes API documentation, product catalogues, an interactive
chart, forms and data tables. Some of these sites were used during
development. This study measures repeatability on a known sample.

## Results

Bulkcrawl led on [all-visit text F1](../../README.md#extraction-quality)
in all nine rounds. Each round covered the same 20 sites for each crawler.
Across the 180 visits per crawler, mean F1 was **68.37%** for Bulkcrawl,
**63.30%** for Firecrawl Local and **29.01%** for Crawl4AI. The narrowest
margin over Firecrawl Local was 0.54 percentage points.

| Mode | Round | Bulkcrawl | Firecrawl Local | Crawl4AI |
| --- | ---: | ---: | ---: | ---: |
| Sequential | 1 | 68.51% | 62.97% | 16.57% |
| Sequential | 2 | 71.75% | 64.37% | 15.36% |
| Sequential | 3 | 65.01% | 62.90% | 13.88% |
| Concurrent | 1 | 65.52% | 64.98% | 25.06% |
| Concurrent | 2 | 69.27% | 57.08% | 35.96% |
| Concurrent | 3 | 68.57% | 65.31% | 47.00% |
| Concurrent | 4 | 68.73% | 61.11% | 31.52% |
| Concurrent | 5 | 68.91% | 65.06% | 40.22% |
| Concurrent | 6 | 69.11% | 65.92% | 35.50% |

Averaging all nine visits for each site, Bulkcrawl beat Firecrawl Local
on nine sites, tied on two and trailed on nine. It beat Crawl4AI on all
20 site averages. Removing one site at a time left a 1.09–7.25 point
lead over Firecrawl Local. The smallest lead came from omitting Spring
Initializr, where Firecrawl Local returned just a divider on every visit.

- Eight of Bulkcrawl's nine visits to ClinicalTrials.gov returned a
  verification prompt with HTTP 200. Each passed the mechanical usability
  check and scored zero. Overall, 172 of 180 Bulkcrawl visits had at least
  one matching phrase and a usable response, compared with 165 for
  Firecrawl Local and 124 for Crawl4AI.
- Four Firecrawl Local results reported HTTP 201 or 204 with content.
  Accepting any status raised its overall F1 to 64.79%. The other scores
  were unchanged. The shared sample covered 46 site-round pairs on 16
  sites sequentially and 107 pairs on 19 sites concurrently.

## Design

We ran three sequential rounds and six rounds with up to four requests in
flight per crawler. Each crawler visited every page once per round and reused
one browser within each 20-page session. That gives **540 visits**. All clients
requested Markdown, forced browser rendering and specified 25-second page
timeouts. The harness added no retries.

- **Bulkcrawl** received independent calls to the local MCP server in public-only
  mode. The client retrieved all chunks of large results, disabled stealth and
  set `waitAfterLoad` to zero.
- **Firecrawl Local** served `/v2/scrape` on loopback with `--browser always`,
  cloud fallback disabled and its default main-content extraction. The local
  API supports a fixed delay but lacks CSS readiness waits. We used its
  built-in settling logic throughout.
- **Crawl4AI** used one `AsyncWebCrawler` with cache bypass, stealth disabled,
  `domcontentloaded`, a zero word threshold and no added delay before returning
  HTML. We scored `raw_markdown`.

Crawl4AI used `delay_before_return_html=0`. These settings do not cover
every tool's defaults or tuning options. No client restricted its output
to the reference region. Page readiness and content selection can both
affect the score.

Each client ran in a separate Linux ARM64 container limited to two CPUs and
2 GiB, with Chromium 156.0.8078.149. The three containers ran simultaneously.
They used the same shuffled list per round with starting positions rotated
by 0, 7 and 14 places so that the clients started on different sites. Each
client used each position equally often. A free worker took the next page.

## Live resource use

Independent medians across the [27 sessions](results/2026-12-23-automatic-sessions.csv)
include startup, Chromium, extraction and shutdown. Memory covers the whole
container. Average memory integrates samples over wall time. Peak uses the
kernel's high-water mark. CPU seconds measure total work across cores.

| Requests at once | Crawler | Wall seconds | CPU seconds | Average MiB | Peak MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 | Bulkcrawl | 37.30 | 23.52 | 262.9 | 443.4 |
| 1 | Firecrawl Local | 44.38 | 30.17 | 411.2 | 603.5 |
| 1 | Crawl4AI | 13.74 | 16.84 | 431.2 | 593.9 |
| Up to 4 | Bulkcrawl | 16.62 | 24.48 | 412.7 | 657.0 |
| Up to 4 | Firecrawl Local | 17.01 | 27.44 | 551.9 | 808.4 |
| Up to 4 | Crawl4AI | 12.39 | 20.33 | 448.3 | 689.7 |

Bulkcrawl had the lowest median average and peak memory in both modes.
In one concurrent round its peak reached 803 MiB, higher than either
competitor in that round. Bulkcrawl used less CPU than Firecrawl Local.
Crawl4AI used the least CPU and often returned early with partial output.
Live measurements vary with page changes, failed visits, shared
host load and network conditions. The [controlled comparison](README.md#automatic-readiness)
checks the same content for all three crawlers.

## Scoring

The [page list](results/2026-12-23-sites.csv) includes the URLs, DOM regions,
readiness selectors for the reference browser and SHA-256 hashes of the UTF-8
reference text. We reused the frozen references from the previous study.
A separate Playwright browser
rendered each page at 800 × 600, waited for the readiness element to become
visible, waited another 1.7 seconds and read `innerText` from the visible
reference regions. All 20 reference files matched their recorded hashes.

1. Parse the native Markdown with markdown-it-py 4.3.0 in CommonMark mode
   with tables enabled and raw HTML disabled. Include visible text and code,
   decode HTML entities, apply Unicode NFKC normalization and case folding,
   then split into words and numbers.
2. Count every consecutive sequence of three tokens as a phrase. For each
   phrase, take the smaller of its reference and output counts. Sum these
   values to obtain `overlap`. Extra repetitions therefore reduce precision.
3. Per visit, recall is `overlap / reference`, precision is
   `overlap / max(output, 1)` and F1 is `2 × overlap / (reference + output)`.
4. The [540 visit records](results/2026-12-23-automatic-phrases.csv) mark `reported`
   when the crawler reported success and returned nonempty Markdown without
   a crawler error prefix or an explicit blocked flag. A blank status means
   the client supplied no HTTP status. A visit is `usable` if it also reported
   HTTP 200. This is a transport and output check. A divider alone can pass
   it and still score zero.
5. **All visits** averages every visit's F1, assigning zero to unusable results.
   **Shared** includes only site and round combinations where all three
   crawlers returned usable results. For shared F1, recall and precision,
   take each site's median across shared rounds, then average the site medians.
   This weights every included site equally.

Run the following command at the repository root to verify the counts and
recompute the percentages offline. The final column relaxes only the HTTP
status requirement. Captured pages and browser profiles stay out of the
source export.

```sh
python3 benchmarks/comparison/live_scores.py
```

Phrase overlap measures agreement with a snapshot. A price change or a new
listing can lower the score even when the crawler captured it correctly.
The structural checks below cover a few aspects of Markdown fidelity.
We did not assess factual accuracy.

## Markdown structure

The secondary checks pool shared visits across the two modes. For
each element type, use only sites with at least one such element in the
reference region. Take the median recall across shared visits per site, then
the mean across sites. The counts come from the same visit CSV. These checks
measure retention and do not penalize unrelated extra elements.

- A heading match requires the same normalized words and numbers in a Markdown
  heading. Repeated headings count up to the number in the reference.
- A link match requires a distinct reference HTTP or HTTPS destination. Resolve
  relative URLs against the final page URL, percent-decode and strip trailing
  slashes before comparing.
- A code match requires the visible text of a reference `pre` element in a
  fenced or indented code block. Only surrounding whitespace and CRLF line
  endings are normalized.

| Crawler | Headings, 17 sites | Link destinations, 18 sites | Exact code, 5 sites |
| --- | ---: | ---: | ---: |
| Bulkcrawl | 83.10% | **70.32%** | **86.67%** |
| Firecrawl Local | **83.59%** | 60.03% | 73.33% |
| Crawl4AI | 48.01% | 47.72% | 63.33% |

# HTTP memory and Markdown performance on 26 sites

Bulkcrawl's median live Markdown batch took **3.28 seconds**, compared
with **3.73 seconds** for Spider 2.54.10. The two crawlers split the four
rounds. Bulkcrawl used less CPU time in every live pair. It used 21% more
peak memory than Spider in the live Markdown runs.

[104 timed runs, site list, hashes and scores](memory-2026-12-27.json) ·
[100,000-page deep crawl](../README.md#large-http-crawls) ·
[Measurement method](#measurement-method)

## Live HTTPS

Four alternating rounds used eight workers, one URL per host and the
same user agent and timeout. All 416 timed results returned status 200
and links, with nonempty Markdown when requested. Each row gives medians.

| Output | Crawler | Seconds for 26 | CPU seconds | Peak RSS (MiB) |
| --- | --- | ---: | ---: | ---: |
| Links | Bulkcrawl | **2.508** | **0.277** | **30.4** |
| Links | Spider | 2.793 | 0.344 | 31.0 |
| Links + Markdown | Bulkcrawl | **3.280** | **0.407** | 43.9 |
| Links + Markdown | Spider | 3.729 | 0.552 | **36.4** |

### How much did network timing matter?

| Round | Bulkcrawl links (s) | Spider links (s) | Bulkcrawl Markdown (s) | Spider Markdown (s) |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 4.71 | 5.15 | 2.45 | 4.33 |
| 2 | 2.46 | 2.56 | 4.11 | 3.80 |
| 3 | 2.47 | 3.02 | 8.66 | 3.66 |
| 4 | 2.54 | 2.27 | 2.42 | 3.37 |

The 2 MB [SQLite SELECT reference](https://www.sqlite.org/lang_select.html)
finished last in all 16 batches. In Bulkcrawl's third Markdown round that
request alone took 7.995 s of the 8.664 s batch. We retained the slow run.
The **mean** Markdown time favored Spider, 3.79 s versus 4.41 s. Four rounds do
not establish a consistent live speed advantage or isolate the effect of
HTTP/2.

## Identical HTML

Eight workers fetched the 26 captured documents eight times per run.
All 208 requests per run were verified. Each row gives the median of
eight runs on the same bytes from an independent local server.

| Output | Crawler | Seconds | Pages/s | CPU seconds | Peak RSS (MiB) |
| --- | --- | ---: | ---: | ---: | ---: |
| Links | Bulkcrawl | **0.070** | **2,991** | **0.435** | **45.7** |
| Links | Spider | 0.091 | 2,298 | 0.573 | 48.1 |
| Links + Markdown | Bulkcrawl | **0.206** | **1,009** | **1.456** | 83.7 |
| Links + Markdown | Spider | 0.271 | 767 | 1.959 | **74.1** |

Spider used 9.6 MiB less peak memory with Markdown. For links only,
Bulkcrawl processed 30% more pages per second using 24% less CPU time.

### Other replay configurations

Each cell gives **Bulkcrawl / Spider**. The one-worker runs used four
copies of the sample. The other runs used eight. The large-page subset
contains the 15 captures with at least 1,000 elements.

| Workers | Pages per run | Rounds | Output | Pages/s | CPU seconds | Peak RSS (MiB) |
| ---: | ---: | ---: | --- | ---: | ---: | ---: |
| 1 | 104 | 4 | Links | 665 / 554 | 0.154 / 0.184 | 24.2 / 21.7 |
| 1 | 104 | 4 | Links + Markdown | 202 / 160 | 0.510 / 0.646 | 35.1 / 25.9 |
| 16 | 208 | 4 | Links | 3,855 / 3,040 | 0.466 / 0.637 | 63.2 / 65.2 |
| 16 | 208 | 4 | Links + Markdown | 1,284 / 1,028 | 1.719 / 2.361 | 120.5 / 98.9 |
| 8 | 120 large | 6 | Links | 1,939 / 1,482 | 0.385 / 0.526 | 49.5 / 52.1 |
| 8 | 120 large | 6 | Links + Markdown | 645 / 482 | 1.311 / 1.789 | 91.2 / 74.1 |

Across **44 paired replays**, Bulkcrawl was faster and used less CPU
time in all 44. Bulkcrawl used less peak memory in 17 of 22 links-only
pairs. Spider used less peak memory in all 22 Markdown pairs.

## Content quality

Both crawlers returned the same
normalized link targets with and without Markdown on all 26 audited pages.

| Live metric | Bulkcrawl | Spider |
| --- | ---: | ---: |
| Main-text phrase precision | **93.27%** | 88.52% |
| Main-text phrase recall | 99.20% | **99.65%** |
| Main-text phrase F1 | **95.95%** | 92.49% |
| F1 weighted by reference word count | **97.17%** | 96.68% |
| Distinct link target recall, either mode | **99.81%** | 95.80% |
| Same-host page target recall, either mode | **99.96%** | 98.84% |
| Table text recall on 14 pages | 98.60% | **99.24%** |
| Pages with a recognizable output table | **9/14** | 3/14 |
| Preformatted text recall on 11 pages | 100% | 100% |

[Phrase F1](#how-to-interpret-the-scores) compares three-word
phrases in rendered Markdown with an independent reference. It rewards
both coverage and low clutter. On this metric Bulkcrawl led on 16 pages,
Spider led on seven and three tied. This test cannot grade meaning or
verify table layout. The sample is weighted toward documentation.

## Bulkcrawl implementation

- Direct HTTPS requests can negotiate HTTP/2. HTTP/1.1 remains available.
  Compressed response chunks go to the decoder without a second copy, and
  the decoder stops checking the file type once the HTML prefix is conclusive.
- The HTML tree shares tag and attribute names, stores short text inline,
  and uses a smaller representation for child and attribute lists.
  Access checks scan response bytes without making a lowercase document.
- Extraction collects each anchor before changing its attributes and can
  reuse the resolved destination in the reading copy. When raw HTML is
  omitted, the cleaned document can reuse the download buffer. Markdown
  rendering takes ownership of child strings and reuses their allocations.

The same code runs for all hosts. We kept the concurrency settings,
request limits and output fields. Bulkcrawl returns anchor records including
duplicates and metadata and supplies cleaned HTML alongside Markdown.
Spider collects distinct crawl targets. Memory includes these differences.

## How to interpret the scores

- We used lxml to isolate the main region, with [explicit reference regions](regions.json)
  for documents with ambiguous or missing landmarks. These are scoring rules
  only. Neither crawler received selectors. We excluded common navigation,
  forms, footers, hidden elements and scripts, and kept table and SVG text.
- We rendered Markdown with markdown-it-py and table support, normalized
  Unicode and case, then compared counts of consecutive three-word phrases.
  Precision measures the share of output phrases present in the reference.
  Recall measures the share of reference phrases recovered. F1 is their
  harmonic mean per page. Reference regions can include ancillary text or
  exclude useful material. This is a coverage and clutter proxy, with no
  human relevance grades or test of semantic equivalence.
- Table and preformatted scores look for each block's phrases anywhere in
  the output. Table presence requires at least one recognized table on the
  page. Neither check guarantees correct cell alignment or executable code.
- Link recall uses all distinct HTTP(S) anchor targets in the original DOM
  before cleaning, including navigation. We normalize URL encoding, map
  loopback back to the original host and ignore scheme, fragment and self
  links. The same-host subset keeps extensionless paths and common web
  document extensions. Spider filters some downloadable files. The all-link
  score includes them. Subsequent visits were outside the benchmark.

## Measurement method

The real-page runs used 26 captures verified by SHA-256 and the same URLs
for fresh live requests. Each crawler fetched a fixed list over HTTP and
extracted links without following them. Both used the same user agent and
a 20-second request timeout. The [Bulkcrawl example](../../../examples/real_http.rs)
uses the public network policy for live requests and the local policy for replay.
The benchmark excludes JavaScript execution and selectors. Captures stay local.
We used release
builds on a 14-core Apple M3 Max, macOS 26.6.2 and Rust 1.99.1.
Each configuration ran alone in a fresh process. Within each round the
engines received the same shuffled list, and their run order alternated.
Each column is a separate median. CPU seconds combine user and system time.
Peak RSS measures the process high-water mark. Local replays exclude the
server. The 100,000-page deep crawl includes its in-process fixture server.

The live measurements record when each result arrived and how long its
fetch took. The [measurements](memory-2026-12-27.json) include the last
result in each batch. Bulkcrawl measures through response decoding.
Spider's streaming fetch also collects links. Neither fetch timer includes
Markdown conversion. Completion is measured from the parsed input list,
while total elapsed time includes process startup and shutdown. Several
requests overlap, so subtracting the final fetch from wall time does not
give the cost of extraction.

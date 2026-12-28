# Streaming benchmarks

## Offline release checks

Use Python 3.11+, Rust and sandboxed Chrome on Linux. On macOS, install
`psutil` in the active Python environment for process-tree sampling. From
the repository root on an idle machine, run

```sh
cargo test --locked --manifest-path core/Cargo.toml --lib content::
cargo build --locked --release -p bulkcrawl-local -p bulkcrawl --bin bulkcrawl --example loopback
python3 benchmarks/scale/regression_test.py
python3 benchmarks/scale/regression.py --soak
```

Omit `--soak` for a shorter local run. GitHub Actions does not run benchmarks. The report in `reports/regression.json`
contains every measurement and the limits used by the run. The default is
three fresh processes per mode. Each deep crawl checks 100,000 unique pages
and one fetch per URL with eight workers. The Markdown path also checks the
heading, all 42 paragraphs and final sentence. The server and crawler share a
process in this workload, so CPU and peak RSS include both.

Each API session checks all responses against local fixtures. It requires the
article, Unicode table text, code and resolved links, including a navigation
link removed from Markdown. The browser has to discover content returned by
a delayed fetch without a readiness selector. Health time starts at process
launch. First scrape time starts after health and includes Chrome startup,
rendering and extraction. Subsequent requests reuse the same client. These
are process-cold starts with normal OS caches.

The long checks send 12,000 HTTP and 480 JavaScript requests in separate
sessions. Sequential requests exercise reuse across API calls. The engine
tests cover retirement within a batch or a shared browser lease. Memory growth
compares median RSS in the second and final quarters, skipping initial warmup.
The sampler reads the server and its descendants every 50 ms and at request
checkpoints. Shared pages can be counted more than once. API CPU uses child
resource accounting after shutdown and can omit detached subprocesses.

The [budget definitions](regression.py) gate median CPU per page, throughput,
startup and warm latency independently. Peak RSS and growth use the worst run.
The long runs are evaluated separately. Absolute limits catch large regressions
locally. Compare full reports on the same hardware for smaller changes.
Any missing content or incorrect fetch count fails the run immediately.

### Isolated Linux container

Build from the exported tree. The following profile exercises a service bound
to `0.0.0.0:$PORT` in a network namespace with only loopback active. The
test generates a temporary API key and grants access to the local fixtures.
It never exposes a host port. Use a fresh container name on each run.

```sh
docker build -f benchmarks/scale/Dockerfile -t bulkcrawl-check .
docker run --name bulkcrawl-check-1 --init --network none \\
  --security-opt "seccomp=$PWD/benchmarks/comparison/seccomp.json" \\
  --cpus=2 --memory=1g --memory-swap=1g --shm-size=256m bulkcrawl-check
docker cp bulkcrawl-check-1:/home/bench/regression.json ./container-results.json
docker rm bulkcrawl-check-1
```

The profile keeps Chrome sandboxing enabled and requires cgroup v2 with
`memory.peak`. Its container totals include the fixture and Python harness.
This models resource limits and process startup locally. It cannot measure
Cloud Run provisioning, image loading or compatibility with its runtime.
Use native hardware for timing. Emulation is useful for compatibility checks.

## Large HTTP crawls

Both Rust crawlers started from **one URL** and discovered the same **100,000
pages** over local HTTP. The table shows medians of ten runs per crawler and
mode on a 14-core Apple M3 Max running macOS 26.6.2 with Rust 1.99.1 on
December 27, 2026. All 40 runs passed the request and output checks.

| Workload | Library | Time | Pages/s | CPU seconds | Peak RSS (MiB) | TCP connections |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| Links only | Bulkcrawl | 1.044 s | 95,828 | 9.095 | 84.2 | 16 |
| Links only | Spider 2.54.10 | 1.261 s | 79,312 | 13.570 | 94.2 | 17 |
| Links + Markdown | Bulkcrawl | 1.276 s | 78,346 | 12.350 | 85.4 | 16 |
| Links + Markdown | Spider 2.54.10 | 1.977 s | 50,574 | 24.810 | 198.3 | 17 |

[All 40 measurements](macos-2026-12-27-memory.json) · [Shared site and checks](site.rs) ·
[Bulkcrawl example](../../examples/loopback.rs)

Bulkcrawl processed **21% more pages per second** for links and **55% more
with Markdown**. It used 33% and 50% less CPU time and 11% and 57% less
peak memory, respectively. Bulkcrawl finished first in nine of ten links-only
pairs and all ten Markdown pairs. It used less CPU time and peak memory in
all 20 pairs.

The same small, balanced pages went through Bulkcrawl's
[direct HTTP and HTML parsing paths](../../docs/extraction.md#http-throughput).
On [26 sites with complex HTML](real/memory.md), Bulkcrawl was faster
and used less CPU time on identical HTML in all 44 replay pairs. Spider
used less peak memory with Markdown. The live Markdown rounds split evenly.

### Comparison settings

The comparison raised Spider's visited-URL memory limit to 150,000
so both crawlers could keep the full set in memory.

Both libraries use a fetch concurrency limit of 16. Bulkcrawl streams typed
results from `CrawlBatch::start_deep` with `httpOnly` and the local network
policy. The links-only mode requests `formats: ["links"]`. Markdown mode
includes Bulkcrawl's normal deep-crawl cleaning and link extraction.

Spider uses `crawl_raw` and streams pages through `subscribe`. For Markdown,
the adapter runs up to 16 concurrent conversions with
`spider_transformations` 2.39.13, ignoring the HTML head. This can overlap
with fetching. The subscription buffer holds up to 1,024 pages for links
and 8,192 for Markdown. An initial Markdown trial with 1,024 slots dropped
94 pages and failed validation. Increasing the buffer raised peak memory.
The RSS figures describe these complete configurations, including the
buffers and server. They do not measure the memory cost of either parser
in isolation.

### What the test measures

The shared fixture serves a tree of roughly 4 KB HTML pages from memory on
loopback. Each has up to 24 child links, one cross-link, a unique heading
and a repeated article body. Neither crawler receives a URL list. Both
must follow navigation links and deduplicate them. There is no JavaScript,
external traffic, artificial latency, pacing delay, sitemap or robots fetch.
See the [JavaScript benchmark](../comparison/README.md#automatic-readiness)
for browser rendering.

The timer starts after generating the site and binding its listener. It
includes crawler setup, HTTP requests, discovery, output processing, per-page
validation and stream completion. Process startup, final counter checks and
writing the summary are outside the timer. The server and crawler share a
process. On macOS, `/usr/bin/time -l` measures CPU time (user plus system)
and maximum resident set size over that entire process, including setup.
Each column reports its own median.

Every run requires exactly one request and one successful result for each
URL. The consumer checks status 200 and rejects duplicates and missing
pages. Links-only runs must return no Markdown. For every Markdown result,
the consumer checks the correct heading, all 42 paragraph markers and the
closing sentence before discarding the text. Bulkcrawl produced 339,988,890
bytes and Spider 335,688,890 bytes per run. These checks verify coverage of
the fixture. They do not rank extraction quality on live websites.

### Run the Bulkcrawl benchmark

Build from the repository root. Start a fresh process for each trial.
The `loopback` example generates the site locally, validates the output
and reports the elapsed time. The comparison used ten rounds per mode,
alternating run order after a 1,000-page check.

```sh
cargo build --locked --release --example loopback
target/release/examples/loopback 100000 links 16
target/release/examples/loopback 100000 markdown 16
```

## HTTP and browser streaming with Python

Run these commands from the repository root with the Python binding installed
and Chrome available. The host needs a Unix `ps` command with PID, PPID and RSS
columns. Run one measurement at a time.

```sh
python3 benchmarks/scale/stream.py http /tmp/bulkcrawl-http.json
python3 benchmarks/scale/stream.py browser /tmp/bulkcrawl-browser.json
```

The script uses `crawlDeep` in streaming mode on a temporary loopback HTTP
server. It follows a tree with duplicate links and back edges. Each request
has a 25 ms server delay. Browser pages render a unique record after another
8–20 ms and check for local storage left behind by a previous document.
The fixture uses the local network policy, checks robots.txt and sets
randomized pacing to zero for this local test. Defaults are 1,025 pages and
four workers. Set `--pages` or `--workers` to change them.

The result includes wall time through the stream's last result, maximum
concurrent document requests, per-page Markdown digests with the ephemeral
port normalized, and memory samples roughly every 200 ms. Each quarter
groups samples by completed page count. The process tree includes the local
server, Python binding, browser and children. Summed RSS can double-count
shared pages and can miss brief peaks. Compare it only to the same test on
the same host. The short run does not establish a long-term memory bound.

Missing or duplicate pages, failed responses, incorrect page markers and
excess concurrency fail the run. The local CLI and MCP limits do not apply
to this library benchmark.

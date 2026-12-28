# Content extraction and browser behavior

## Cleaning and Markdown

The default cleaner drops ordinary controls. When a button contains a structured
result, such as a departure time and a destination, the cleaner can keep its
fields as text and remove the interactive wrapper. It also recognizes tab and
accordion titles, selected values and document outlines. These are heuristics.
Short records can be missed, and a detailed action can look like a record.
Use `"includeTags": ["button"]` to retain button elements or
`"excludeTags": ["button"]` to remove them and their contents.

Markdown preserves indentation in plain and syntax-highlighted code examples.
When symbols inside a fenced example link to documentation, Markdown lists
those destinations once at the end of the document. It also labels empty
permalinks with their headings, separates adjacent options and keeps chapter
lists and pagination identified within the main content.

Inline SVG diagrams contribute labels in document order. Text spans within
a label stay together. The extractor skips hidden groups and definitions.
In collapsed panels that would otherwise be removed with their controls,
it can keep figures with multiple text labels. This recovery is disabled
when `excludeTags` is set. Plain text cannot represent the geometry of a
diagram. Request `rawHtml` if you need the original figure.

When a document has a main landmark, the cleaner checks surrounding navigation
and sidebars for groups of links with little accompanying prose. It also checks
for interactive consent panels and hidden menus. A class name alone is
insufficient. Inactive reference tabs and article headers can still contribute
to Markdown. Plain text continues to omit hidden elements.

An embedded data image contributes its alternative text when available.
Markdown omits the inline payload. Empty link targets no longer become
visible URL labels. Link discovery still uses the original document, including
destinations removed from the reading text. Request `links` for the link list
or `rawHtml` for the original markup.

## Link destinations

Bulkcrawl resolves relative links against the final page URL after redirects.
If the page declares a `<base href>`, the first such element sets the base
for the whole document. A relative base is itself resolved against the final
URL. An invalid base or a `data:` or `javascript:` base falls back to the
document URL. A canonical link stays in `metadata.canonical` and has no
effect on these destinations.

Deep crawls collect links before cleaning, even when the caller only requests
Markdown. A link in a sidebar can therefore lead to another page even if the
sidebar is absent from the returned Markdown. Scope, robots rules, duplicate
handling and crawl limits still apply.

For link discovery alone, set `crawlOptions.formats` to `["links"]`. This
omits Markdown and cleaned HTML from the results. Set `httpOnly` to `true`
to skip the content check for browser fallback too. Omit `formats` to keep
the default outputs. See the [100,000-page example](../examples/loopback.rs).

## HTTP throughput

For direct HTTP-only batches and deep crawls, Bulkcrawl can reuse an
asynchronous client across depth levels. HTTPS connections negotiate HTTP/2
when the server supports it. HTTP/1.1 remains available. Compressed downloads
pass chunks directly to the decoder. Workers share the concurrency limit
and apply memory checks, pacing and backoff. Each redirect goes through the
configured network policy. Options such as robots rules, crawl delays,
proxies, custom headers, location overrides, publisher Markdown and callbacks
use the existing HTTP transport. Set `userAgent` to send the same crawler
identity across transports.

After buffering the response, HTTP-only link discovery can read anchors
and metadata as HTML tokens without building the body tree. It preserves
repeated links, their labels and their order. A late base URL, nested
anchors or unsupported markup can trigger a full parse.

For reading formats, simple balanced HTML can go straight into the document
tree. More complex pages use html5ever's tree builder, which can now write
directly into Bulkcrawl's nodes. When markup requires moving earlier nodes
or the scanner encounters unsupported syntax, Bulkcrawl retries with the
standard HTML5 parser. The parser shares repeated tag and attribute names,
stores short text inline and uses compact lists for child nodes. Cleaning
and Markdown conversion reuse the tree. When you omit `rawHtml`, the HTTP
response buffer can hold the cleaned HTML after parsing.
Compare [small generated pages](../benchmarks/scale/README.md#large-http-crawls)
with [complex real pages](../benchmarks/scale/real/memory.md).

## Waiting for dynamic pages

Browser captures of Markdown, text, cleaned HTML or links automatically wait
for rendered content when no `waitForSelector` or positive `waitAfterLoad`
is supplied. Bulkcrawl watches main-frame scripts, fetches and XMLHttpRequests
from the start of navigation. It tracks up to 512 outstanding request IDs
without storing response bodies. When data arrives, it checks the page again.

On scripted pages, Bulkcrawl looks for 110 ms without changes to child nodes
or text. A main region with fewer than 48 characters gets up to 2.2 seconds
to start filling. Regions with 48–399 characters get up to 650 ms. Pages without
scripts skip this DOM observation. The entire automatic phase after navigation
uses at most six seconds or one third of the remaining timeout, whichever is
shorter.

During continuous DOM changes, Bulkcrawl also samples the rendered text every
350 ms. Unchanged text can settle even when decorative elements keep changing.
With requests still in flight, two matching text fingerprints at least 1.5
seconds apart can end this phase early. This shortcut requires at least 48
characters and no explicit busy state in the reading region. A long poll on
a sparse page can still consume the full budget. A populated page may look
stable before a slow update arrives. Use an explicit wait when a specific
update is required.

Bulkcrawl then checks for visible busy regions and indeterminate progress
indicators before running interactions. It waits until they clear, up to
1.5 seconds or one third of the remaining timeout, whichever is shorter.
Explicit waits preserve this indicator check. Both checks are skipped for
`waitUntil: "commit"`, raw HTML alone and status-only requests.

Collapsed indicators with no visible area are ignored. If multiple loaders
are replaced by readable content and a new progress bar, the check can finish
after the visible text length stabilizes for 160 ms. An original loader or
an explicit busy state still gets the full wait budget. The same budget
covers code examples that start out empty as a group and fill in later.
A lone blank example or a mix of filled and blank examples adds no wait.
The crawler also checks for groups of empty cards with space reserved for
components. These can start loading data after the page heading appears.
Without an explicit post-load delay, the first 250 ms of the same budget
can also cover partially rendered grids, empty tab panels, skeletons or
labelled spinners. A visible table with a header and a template comment
in its empty body gets the same grace period for its first row, even
when responsive styles hide the header. Empty
panels linked to a selected tab and groups of skeletons marked as loading
can use up to 600 ms of that same budget.
An inactive tab or a status icon inside a labelled link or button does
not trigger this extra wait. Pending pages listen for DOM changes and group bursts
of updates into one check. A timer also catches CSS-only changes. Pages
that are ready on the first indicator check skip the indicator observer.

## Browser and connection reuse

Within a multi-page crawl, Bulkcrawl can reuse a tab for ordinary reads of
the same origin. It scales Chrome's composited image to a quarter of its
width and height. The page still sees an 800 × 600 CSS viewport and a
device pixel ratio of 1. The browser continues to run animation frames and
load page assets. Screenshots, PDFs, interactions, stealth and instrumented
captures use the normal rendering path.

Eligible single-page reads on a reused browser also use the smaller image.
For plain automatic reads on a shared client, Bulkcrawl launches Chromium
with the baseline JavaScript compiler and disables Maglev and TurboFan.
This reduces compilation work for short visits. Long computations can run
slower. The browser pool separates these sessions from interactive and
explicitly timed reads. Externally managed browsers keep their launch flags.

On every second reset of a plain read tab, Bulkcrawl asks Chrome to collect
discarded JavaScript objects. This happens on an empty document with scripts
disabled, after capture. If cleanup fails, the crawler discards the context.

For a single direct HTTPS browser visit with the local network guard, the
crawler can start DNS resolution and a TCP connection during tab setup. It
checks the destination before connecting and reserves that socket for a
single matching origin. If the first connection stalls for 200 ms, the
relay can try another validated address in parallel. It skips preconnection for upstream proxies,
crawl rules, hooks, managed browsers and retries. Browser contexts stay
isolated across scrapes, even when the client reuses Chromium. Concurrent
connections through one relay can share an in-progress DNS lookup. Each
connection checks the returned addresses against its own policy.

Overlapping single-page browser reads on the same client can share a
Chromium process. They must use the same timeout, browser configuration
and network policy. Each read still gets its own disposable context,
page and network guard. An overlapping call stops speculative tab setup.
The last reader returns the browser to the idle pool after cleanup. For
a continuous stream of overlapping calls, the next reader starts a new
browser after 384 admissions and existing reads finish on the old one.

By default, the client launches Chrome on demand and keeps no spare tab.
Set `BULKCRAWL_PREPARE_TAB=1` to trade extra CPU and renderer memory for
lower latency on repeated sequential reads. Once reused, Chromium can
prepare one fresh background tab while the current page loads. The
tab remains at `about:blank` in its own context until the next eligible
call. A reserved guard port does not listen while idle. Prepared tabs
are single-use. The idle tab expires after two seconds. The browser
itself remains available for up to 30 seconds. On longer visits the crawler
releases the extra tab under memory pressure or when the active renderer
reports at least 32 MiB of live JavaScript, DOM and backing storage. The
page itself can continue using memory as needed.
Plain read targets skip the extra DevTools response-body buffer, utility
world, performance metrics and log subscription. Network and console
capture, hooks, upstream proxies, managed browsers, stealth, interactions,
HTTP-first calls, crawl rules and retries use the normal setup.

Within one batch or deep crawl, an ordinary same-origin tab can serve up
to 96 visits. The crawler clears storage, cookies, permissions, cache,
history and page state between visits. A failed reset, iframe, worker,
authentication or cross-origin request disqualifies the tab for reuse.
In a long batch or deep crawl, Bulkcrawl also replaces the owned browser
after 384 eligible browser visits. Active visits finish first. The next
visit pays the cost of starting Chromium again. The crawl keeps its queue,
rate limits, robots rules and network guard. Independent single-page calls,
managed browsers, hooks, proxies, interactions and retries do not trigger
this batch reset.

Crawler-owned Chromium sessions skip the unused spare renderer. On Linux
with glibc, the local MCP and REST servers ask the allocator to return unused heap
pages after each scrape or crawl. Cached MCP results remain readable.

## Selector handling

The browser follows selector replacements and observes changes in dimensions
and CSS transitions while waiting for visibility. A timer covers changes that
do not produce an event. Navigation, redirect handling and extraction share
one document response stream. Other network events still reach telemetry.
While a simple HTML tag, ID, class or literal attribute selector is missing,
changes to unrelated attributes do not trigger a fresh query. On a plain
read with a required selector, the same browser command can capture HTML
when the document has finished loading, the selector is visible and there
are no signs of pending content. If JavaScript inserts the selector later,
Bulkcrawl waits for two render frames before checking the page again in
a separate browser task. If the tab stops rendering, that wait is capped
at 250 ms and shortened when the selector deadline is near.
Loading indicators, partially populated components, explicit waits and
page actions still follow the full readiness and capture sequence.

On unattended local browser scrapes with a required selector, a short
verification page with a visible manual prompt can return an explicit
failure after ten seconds. The prompt must be unchanged at eight and ten
seconds and the selector must still be absent. Interactive, hooked, managed
and stealth sessions keep their own waits. The crawler never clicks a
verification prompt or treats the prompt as a successful selector match.

Cleaned output skips closed dialogs, hidden forms and a site banner alongside
the main region. It can keep descriptive choices in a prompted list without
keeping the buttons themselves. Collapsed instructions and other reference
material may still be included. Use `rawHtml` for the original markup.

The [local streaming benchmark](../benchmarks/scale/README.md) checks throughput,
memory and result integrity on 1,025 linked pages.

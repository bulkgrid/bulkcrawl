# Third-party notices

The optional comparison benchmark includes the unmodified Docker seccomp profile
from Microsoft Playwright v1.56.1 (`benchmarks/comparison/seccomp.json`), under
Apache-2.0. Its source is
https://github.com/microsoft/playwright/blob/v1.56.1/utils/docker/seccomp_profile.json;
the license text is included in `licenses/sources/Apache-2.0.txt`. Competitor
packages are downloaded into the local benchmark image and are not vendored
into Bulkcrawl's application source or release binary.

The Rust Markdown converter in `core/src/content/markdown.rs` adapts behavior and
algorithms from Turndown (Copyright 2017 Dom Christie, MIT) and its bundled
collapse-whitespace implementation (Copyright 2014 Luc Thevenard, MIT).
Their license texts are included in `licenses/turndown.txt` and
`licenses/collapse-whitespace.txt`.

Dependency declarations, bundled notices and required source archives are
checked by `scripts/license-audit.py --matrix --strict`. Release archives include
these materials. The check is an inventory and completeness check, not a legal opinion.

The DOM scripts in `src/page_scripts` are adapted from the existing Bulkgrid
TypeScript crawler (`contentEnhancers.ts` and `cmpUtils.ts`). Their source
provenance is recorded in each script. Bulkgrid-derived project sources are
covered by the root project license; the attributions below identify their origin.

The native LLM extraction/filtering and discovery scheduling behavior in
`core/src/llm_extraction.rs`, `core/src/llm_filter.rs` and
`core/src/seed_checks.rs` is adapted from the Bulkgrid TypeScript crawler.
Synthetic contracts under `tests` record reference behavior without requiring
the original platform at build or test time.

Native robots rules and scheduler priority behavior are adapted from Bulkgrid's
RobotsService and CrawlOrchestratorService. Collected dependency notices are in
`licenses/dependencies`. The machine-readable dependency inventory and unresolved
license-file list are generated locally in `reports/dependency-licenses.json`
and `reports/license-files-check.json`; development reports are excluded from
the public source export.

## MPL-2.0 source availability

The unmodified Cargo source archives for cssparser, cssparser-macros,
dtoa-short and selectors are included in `licenses/sources/` together with
the MPL 2.0 text. Each .crate file is a gzip-compressed tar archive.
The manifest in that directory records the upstream repositories, versions
and SHA-256 checksums verified against Cargo.lock.

The same directory contains source archives for fxhash 0.2.1, mac 0.1.1 and
sptr 0.3.2 and a copy of the Apache 2.0 text for their Apache license option.
The standard texts are separate from upstream attribution files.
These three packages and selectors 0.31.0 do not ship standalone license
files at the inspected revisions. For each, the Bulkcrawl audit generates
a SOURCE-NOTICE.txt from the exact published source archive. It identifies
the original repository revision, source excerpt, declared terms, selected
license and checksum. These are project-assembled notices. Review them
alongside the original source before publication.

Additional notices obtained from pinned upstream commits are recorded in
`licenses/upstream-notices.json`. Run `python3 scripts/license-audit.py --matrix --strict` to refresh and check the target inventories.


## Native stealth browser support

`vendor/chromiumoxide` contains Chromiumoxide 0.9.1 with the Bulkcrawl modifications documented in `vendor/chromiumoxide/BULKCRAWL_PATCH.md`. The upstream MIT and Apache-2.0 licenses are included there. The upstream revision is a7e2bb835b9643410f9e3dc044f0d947e96cbfa4.

`src/stealth-chrome-args.json` records the launch switches from the locally installed Patchright 1.63.0 distribution (Apache-2.0; derived from Playwright). Protocol behavior is implemented in Rust rather than copying the JavaScript driver. The optional console capture in `src/stealth-console.js` follows the existing Bulkgrid TypeScript UndetectedAdapter's approach. These records preserve the upstream origins of the native implementation.

The bounded automatic challenge wait in `src/challenge.rs` adapts behavior from
Bulkgrid's `waitForBrowserChallenge.ts`. The native language override follows the
installed Patchright 1.63.0 driver's handling of a locale without a custom user agent.

# Bulkcrawl Chromiumoxide patch

Upstream: https://github.com/mattsse/chromiumoxide, published crate 0.9.1, revision `a7e2bb835b9643410f9e3dc044f0d947e96cbfa4`. License: MIT OR Apache-2.0 (texts alongside this file).

The root Cargo dependency uses this pinned local source. This is a deliberately narrow native patch, not an unmodified upstream dependency or a port of the entire Patchright driver. `BULKCRAWL.patch` records the changes against the published crate. Existing non-stealth behavior remains the default inside Chromiumoxide.

Changes gated by `BrowserConfigBuilder::stealth(true)`:

- Propagate the mode to handler, target and page state; expose `Page::is_stealth()`.
- Omit automatic `Runtime.enable`, `Log.enable` and `Performance.enable`.
- Resolve evaluation contexts directly with `Page.createIsolatedWorld` instead of depending on Runtime context events. Resolve again after navigation; preserve explicitly supplied context/object identifiers.
- Omit automatic extension disabling and the upstream persistent utility-world initialization.

Bulkcrawl also uses Chromiumoxide's existing `disable_default_args()` and native viewport APIs, the pinned Patchright launch-switch snapshot, and native profile preferences. Sandbox behavior is retained. The normal and stealth browsers are separate pool entries; cookies/storage remain isolated per crawl.

Known boundaries: Chromiumoxide retains its CDP port transport, frame handling and native input implementation. This patch does not reproduce every Patchright worker, binding, frame, locator or input patch. Language preferences use the native Chrome profile and are not spoofed through JavaScript. Console capture is opt-in and uses a page script instead of Runtime console subscriptions. Public page evaluation uses isolated worlds by default, with the existing Bulkgrid convention for `window.__` diagnostics evaluated in the main world. Arbitrary main-world globals may therefore behave differently from normal mode.

Validation is in `src/stealth.rs`, `tests/stealth-browser.test.cjs` and `tests/proxy-env-browser.test.cjs`. Regenerate the patch against the same published source after editing. Review these modifications when upgrading Chromiumoxide or the Patchright launch profile.

The reference driver describes its [stealth patches](https://github.com/Kaliiiiiiiiii-Vinyzu/patchright#patches); the launch switches here were extracted from the installed 1.63.0 distribution rather than repository HEAD.

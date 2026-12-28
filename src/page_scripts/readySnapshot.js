// Only skip the larger readiness program if none of its loading signals
// can match. A possible match or serialization error keeps the normal path.
async function (visible, remainingMs) {
    // A selector inserted during hydration can precede the data it labels.
    // Let the observer and two paint callbacks finish. A component can
    // mount on one frame and populate its fields on the next. Run the
    // full readiness check separately after an asynchronous match.
    if (visible !== true) {
        const deadline = performance.now() + remainingMs;
        if (!await visible) return false;
        // Two frames can take more than 50 ms on a slow display. Usually both
        // arrive well before this fallback. Reserve half the remaining time
        // for the browser round trip and the next content check.
        const paintBudget = Math.min(250, Math.floor((deadline - performance.now()) / 2));
        if (paintBudget <= 0) return true;
        await new Promise(resolve => {
            let frame = requestAnimationFrame(() => {
                frame = requestAnimationFrame(() => {
                    clearTimeout(timer);
                    setTimeout(resolve, 0);
                });
            });
            const timer = setTimeout(() => {
                cancelAnimationFrame(frame);
                resolve();
            }, paintBudget);
        });
        return true;
    }
    if (document.readyState !== 'complete') return true;
    try {
        const root = document.querySelector('main,[role="main"]') || document.body;
        if (!root || document.querySelector('[aria-busy="true"],progress:not([value]),[role="progressbar"]:not([aria-valuenow])')
            || root.querySelector('pre > code:empty,[style*="min-height" i],fieldset > legend:only-child,'
            + '[aria-colcount],[role="tabpanel"]:empty,[class*="skeleton" i],[class*="loading" i],[class*="spinner" i]')) return true;
        for (const body of root.querySelectorAll('thead + tbody')) {
            if (!body.childElementCount) return true;
        }
        return (document.doctype ? new XMLSerializer().serializeToString(document.doctype) : '')
            + (document.documentElement?.outerHTML || '');
    } catch {
        return true;
    }
}

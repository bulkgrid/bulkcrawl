// Only skip the larger readiness program if none of its loading signals
// can match. A possible match or serialization error keeps the normal path.
async function (visible) {
    // A selector inserted during hydration can precede the data it labels.
    // Let the observer and two paint callbacks finish. A component can
    // mount on one frame and populate its fields on the next. Run the
    // full readiness check separately after an asynchronous match.
    if (visible !== true) {
        if (!await visible) return false;
        // Use a fixed upper bound even if the tab gets no frames.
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
            }, 50);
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

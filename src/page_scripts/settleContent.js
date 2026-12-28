// Watch a scripted document through its first render and data updates.
// Return a small fingerprint for comparing readable text across probes.
// Never send the page text over CDP as part of the readiness check.
async function (budget, elapsed) {
    if (!document.scripts.length) return null;
    const start = performance.now() - elapsed;
    const end = start + budget;
    const quiet = 110;
    return new Promise(resolve => {
        let changed = performance.now();
        let sampleBy = changed + 350;
        let previous;
        let timer;
        let wake;
        const schedule = when => {
            wake = Math.min(end, when);
            timer = setTimeout(check, wake - performance.now());
        };
        const observer = new MutationObserver(() => {
            changed = performance.now();
            // Wake early when a previously empty mount starts filling.
            if (changed + quiet < wake) {
                clearTimeout(timer);
                schedule(changed + quiet);
            }
        });
        function check() {
            const now = performance.now();
            if (now >= end) {
                observer.disconnect();
                return resolve(null);
            }
            // Decorative mutations may never stop. Compare actual rendered
            // text at a bounded rate even when the DOM is continuously busy.
            if (now < changed + quiet && now < sampleBy)
                return schedule(Math.min(changed + quiet, sampleBy));
            const root = document.querySelector('main,[role="main"]') || document.body;
            const text = root?.innerText?.trim() || '';
            const grace = text.length < 48 ? 2200 : text.length < 400 ? 650 : 0;
            const moving = now < changed + quiet && (text.length < 48 || text !== previous);
            previous = text;
            sampleBy = now + 350;
            if (moving) return schedule(Math.min(changed + quiet, sampleBy));
            if (now < start + grace) return schedule(start + grace);
            observer.disconnect();
            if (text.length < 48 || root.closest('[aria-busy="true"]')
                || root.querySelector('[aria-busy="true"]')) return resolve(null);
            let hash = 0;
            for (let i = 0; i < text.length; i++) hash = (Math.imul(hash, 31) + text.charCodeAt(i)) | 0;
            resolve([text.length, hash]);
        }
        observer.observe(document, {subtree: true, childList: true, characterData: true});
        schedule(changed + quiet);
    });
}

// A selector can remain missing on a document that only offers a manual
// verification step. Never treat a CAPTCHA embedded in content as a block.
(selector => {
    const body = document.body;
    if (!body || document.readyState !== 'complete' || document.querySelector(selector)
        || document.querySelector('meta[http-equiv="refresh" i],article,table,[aria-busy="true"],progress,[role="progressbar"]')) return null;
    const text = body.innerText.trim();
    if (!text || text.length > 512
        || !/\b(?:(?:checking|verifying|verify|check) (?:your |the )?(?:browser|identity|connection)|verify (?:that )?you(?: are|'re) (?:a )?human|human verification|security check|complete (?:the |a )?captcha)\b/i.test(text)) return null;
    // Respect longer advertised redirects or countdowns.
    if (/\b(?:minutes?|hours?)\b/i.test(text)
        || Array.from(text.matchAll(/(\d+)\s*(?:s|secs?|seconds?)\b/gi)).some(m => Number(m[1]) > 8)) return null;
    const visible = el => !el.closest('[hidden],[aria-hidden="true"]') &&
        el.getClientRects().length && (!el.checkVisibility ||
            el.checkVisibility({checkOpacity:true, checkVisibilityCSS:true}));
    // Verification widgets may submit through a hidden response field.
    // Visible form fields are a reason to keep waiting for the real page.
    if (Array.from(body.querySelectorAll('textarea,select,input:not([type="hidden"])')).some(visible)) return null;
    for (const el of body.querySelectorAll('a[href],button,iframe,[role="button"],[role="checkbox"]')) {
        if (!visible(el)) continue;
        const label = [el.title, el.getAttribute('aria-label'), el.innerText].join(' ');
        // A background verification script or tracking iframe alone is
        // insufficient. Require a visible prompt or a manual handoff link.
        const prompt = /\b(?:captcha|recaptcha|hcaptcha|verify (?:you|now)|i(?:'m| am) not a robot)\b/i.test(label);
        const manual = el.matches('a[href]') && /\b(?:click|continue|verify|proceed)\b/i.test(text)
            && /\/(?:[a-z]*captcha|verify|verification|challenge)(?:[\/.?#_-]|$)/i.test(el.pathname);
        if (prompt || manual) return [performance.timeOrigin, location.href, text, label, el.href || el.src || ''];
    }
    return null;
})

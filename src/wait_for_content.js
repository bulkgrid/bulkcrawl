// Check loading states in the document. A zero-height progress bar can stay
// in the DOM after a component has finished loading.
async function (budget, checkFirstPaint) {
    const end = performance.now() + budget;
    const indicator = '[aria-busy="true"],progress:not([value]),[role="progressbar"]:not([aria-valuenow])';
    const main = 'main,[role="main"]';
    // Some highlighters create all the examples before fetching the grammar.
    // A single blank example or a mixture of blank and filled examples is
    // common in static documents and does not indicate a pending render.
    const region = () => document.querySelector(main) || document.body;
    // Install an observer only for a pending page. Coalesce bursts into
    // one check and keep a timer for CSS transitions and quiet documents.
    const nextChange = (until, interval) => new Promise(resolve => {
        const due = Math.min(until, performance.now() + interval);
        const finish = () => {
            observer.disconnect();
            clearTimeout(timer);
            resolve();
        };
        const observer = new MutationObserver(() => {
            // Only schedule once for this burst. A fresh check reads the
            // current DOM, including changes made after disconnect().
            observer.disconnect();
            if (due - performance.now() > 8) {
                clearTimeout(timer);
                timer = setTimeout(finish, 8);
            }
        });
        let timer = setTimeout(finish, due - performance.now());
        observer.observe(document, {
            subtree: true, childList: true, characterData: true,
            attributeFilter: ['aria-busy','aria-valuenow','aria-hidden','aria-colindex',
                             'aria-colcount','aria-selected','role','class','hidden','value'],
        });
    });
    const exampleVisible = el => !el.closest('[hidden],[aria-hidden="true"],nav,footer')
        && el.parentElement.getClientRects().length;
    let examples;
    const emptyExamples = () => {
        const root = region();
        if (!root || (!examples && !root.querySelector('pre > code:empty'))) return [];
        const blocks = Array.from(root.querySelectorAll('pre > code')).filter(exampleVisible);
        const blank = blocks.filter(el => !el.textContent.trim());
        // A renderer may fill the group one block at a time.
        if (blank.length > 1 && blank.length === blocks.length) examples = new WeakSet(blank);
        return examples ? blank.filter(el => examples.has(el)) : [];
    };
    // Component frameworks often mount a group of empty cards before
    // importing the module that renders their content. Look for an empty
    // mount point with reserved space and a sibling in an otherwise empty
    // container. A single spacer, an image or a filled card is not enough.
    const emptyCards = () => {
        const cards = new Set();
        for (const slot of region()?.querySelectorAll('[style*="min-height" i]') || []) {
            const card = slot.parentElement;
            if (!card || card.childElementCount < 2 || slot.childElementCount
                || slot.firstChild?.nodeType !== Node.COMMENT_NODE
                || !(parseFloat(slot.style.minHeight) > 0) || card.textContent.trim()
                || card.closest('nav,footer,aside,[hidden],[aria-hidden="true"]')
                || card.querySelector('img,svg,video,iframe,canvas,input,button')) continue;
            const rect = slot.getBoundingClientRect();
            if (rect.height && rect.width) cards.add(card);
        }
        return cards.size > 1 ? Array.from(cards) : [];
    };
    // At first paint a grid can have only the first chunk of cells, or
    // the server can have emitted empty tab panels and skeletons. These
    // weaker hints get a short grace period only without a caller delay.
    // A virtual grid may intentionally never mount its final column.
    if (checkFirstPaint) {
        const start = performance.now();
        const grace = Math.min(end, start + 250);
        const extended = Math.min(end, start + 600);
        const partialUntil = () => {
            const root = region();
            if (!root) return 0;
            const visible = el => !el.closest('nav,aside,footer,[hidden],[aria-hidden="true"]')
                && el.getClientRects().length;
            let until = 0;
            // A group of choices may arrive after the list it filters.
            // Look for a labelled group with only a template placeholder
            // and a sibling group. Static legends alone are not a signal.
            for (const legend of root.querySelectorAll('fieldset > legend:only-child')) {
                const group = legend.parentElement;
                if (group.disabled || !legend.textContent.trim() || !visible(group)
                    || group.textContent.trim() !== legend.textContent.trim()
                    || !Array.from(group.childNodes).some(n => n.nodeType === Node.COMMENT_NODE)) continue;
                if (Array.from(group.parentElement.children).some(sibling =>
                    sibling !== group && sibling.matches('fieldset') && sibling.querySelector('legend'))) {
                    until = grace;
                    break;
                }
            }
            // Tables can load independently. A template marker can be
            // waiting for its first row even if another table is filled.
            // Responsive styles often hide just the header on narrow screens.
            for (const body of root.querySelectorAll('thead + tbody')) {
                if (body.childElementCount || body.textContent.trim()) continue;
                const table = body.parentElement;
                if (table.matches('table') && body.previousElementSibling.querySelector('th')
                    && visible(table) && !body.matches('[hidden],[aria-hidden="true"]')
                    && Array.from(body.childNodes).some(n => n.nodeType === Node.COMMENT_NODE)) {
                    until = grace;
                    break;
                }
            }
            for (const grid of root.querySelectorAll('[role="grid"][aria-colcount],[role="treegrid"][aria-colcount]')) {
                const count = Number(grid.getAttribute('aria-colcount'));
                if (Number.isSafeInteger(count) && count > 1 && visible(grid)
                    && grid.querySelector('[role="gridcell"][aria-colindex]')
                    && !grid.querySelector(`[role="gridcell"][aria-colindex="${count}"]`)) until = grace;
            }
            let empty = 0;
            let loading = 0;
            const hints = '[role="tabpanel"]:empty,[class*="skeleton" i],[class*="loading" i],[class*="spinner" i]';
            for (const el of root.querySelectorAll(hints)) {
                if (!visible(el) || el.textContent.trim()) continue;
                if (el.matches('[role="tabpanel"]')) {
                    // A panel linked in both directions to the selected tab
                    // is a stronger signal than a collection of blank panels.
                    const tab = document.getElementById(el.getAttribute('aria-labelledby') || '');
                    if (el.id && tab?.matches('[role="tab"]') && tab.getAttribute('aria-controls') === el.id) {
                        if (tab.getAttribute('aria-selected') === 'false') continue;
                        if (tab.getAttribute('aria-selected') === 'true') return extended;
                    }
                } else {
                    const classes = el.getAttribute('class').toLowerCase().split(/[\s_-]+/);
                    if (!classes.some(c => c === 'loading' || c === 'skeleton' || c === 'spinner')) continue;
                    // A status icon in a labelled control is not a blank
                    // component. Explicit busy regions are checked separately.
                    if (el.matches('[role="img"]') && el.closest('a,button')?.textContent.trim()) continue;
                    if (classes.includes('loading') && classes.includes('skeleton') && ++loading >= 2)
                        return extended;
                }
                if (el.hasAttribute('aria-label') || el.hasAttribute('title') || ++empty >= 2) until = grace;
            }
            return until;
        };
        while (performance.now() < extended) {
            const until = partialUntil();
            if (performance.now() >= until) break;
            await nextChange(until, 25);
        }
    }
    let cards = emptyCards();
    const loading = (node, hasMain) => {
        if (node !== document.body && hasMain && !node.closest(main)) return false;
        if (node.closest('nav,footer,button,[hidden],[role="navigation"]')) return false;
        if (node.checkVisibility && !node.checkVisibility({checkOpacity:true, checkVisibilityCSS:true})) return false;
        const rect = node.getBoundingClientRect();
        return rect.width > 0 && rect.height > 0;
    };
    const active = () => {
        const nodes = document.querySelectorAll(indicator);
        cards = cards.filter(card => card.isConnected);
        const pending = emptyExamples();
        for (const card of cards) {
            if (!card.textContent.trim() && card.getClientRects().length) pending.push(card);
        }
        if (!nodes.length) return pending;
        const hasMain = document.querySelector(main);
        for (const node of nodes) {
            if (loading(node, hasMain)) pending.push(node);
        }
        return pending;
    };
    let pending = active();
    if (!pending.length) return;
    // Keep identities for replacement checks without retaining entire
    // subtrees once a framework discards its placeholders.
    const initial = new WeakSet(pending);
    const size = () => region()?.innerText.trim().length || 0;
    // A loader that first appears inside a newly mounted card is part of
    // its initial render. Allow that load to finish too.
    const canRefresh = pending.length > 1 && !cards.length && !examples;
    const before = canRefresh ? size() : 0;
    // One original placeholder is sufficient to keep waiting. During
    // hydration avoid repeatedly measuring every card, code block and
    // progress bar. Always rediscover replacements before declaring ready.
    const stillPending = node => {
        if (!node.isConnected) return false;
        if (examples?.has(node) && node.matches('pre > code') && !node.textContent.trim()
            && region()?.contains(node) && exampleVisible(node)) return true;
        if (cards.includes(node) && !node.textContent.trim() && node.getClientRects().length) return true;
        return node.matches(indicator) && loading(node, document.querySelector(main));
    };
    let secondary;
    let length;
    let since;
    while (true) {
        if (performance.now() >= end) return;
        const original = pending[pending.length - 1];
        pending = null;
        await nextChange(secondary ? Math.min(end, since + 160) : end, 40);
        if (initial.has(original) && stillPending(original)) {
            pending = [original];
            continue;
        }
        pending = active();
        if (!pending.length) return;
        // After parallel placeholders are replaced with new readable text,
        // a nested widget may start a separate refresh. Only end that wait
        // if the new content has settled. Keep waiting on original loaders,
        // explicit busy states and placeholder-to-placeholder transitions.
        const last = pending[0];
        if (canRefresh && pending.length === 1 && !initial.has(last)
            && !last.matches('[aria-busy="true"],pre > code')) {
            const current = size();
            if (secondary !== last || current !== length || current <= before) {
                secondary = last;
                length = current;
                since = performance.now();
            } else if (performance.now() - since >= 160) {
                return;
            }
        } else {
            secondary = undefined;
        }
    }
}

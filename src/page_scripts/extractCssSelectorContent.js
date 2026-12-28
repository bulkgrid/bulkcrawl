// Adapted from Bulkgrid contentEnhancers.ts::extractCssSelectorContent
(({ selectors }) => {
    const fragments = [];
    selectors.forEach(selector => {
        const matches = document.querySelectorAll(selector);
        matches.forEach(element => {
            fragments.push(element.outerHTML);
        });
    });
    return {
        fragments: fragments.length,
        html: fragments.join('\n'),
    };
})

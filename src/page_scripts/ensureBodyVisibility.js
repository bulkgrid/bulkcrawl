// Adapted from Bulkgrid contentEnhancers.ts::ensureBodyVisibility
(() => {
    const body = document.body;
    if (!body) {
        return { hasBody: false, isVisible: false, info: null };
    }
    const style = window.getComputedStyle(body);
    const isVisible = style.display !== 'none' && style.visibility !== 'hidden' && style.opacity !== '0';
    return {
        hasBody: true,
        isVisible,
        info: {
            display: style.display,
            visibility: style.visibility,
            opacity: style.opacity,
            textLength: body.innerText.length,
            classList: Array.from(body.classList),
        },
    };
})

// Adapted from Bulkgrid contentEnhancers.ts::removeOverlayElements
(async () => {
    const isVisible = (elem) => {
        const style = window.getComputedStyle(elem);
        return style.display !== 'none' && style.visibility !== 'hidden' && style.opacity !== '0';
    };
    const commonSelectors = [
        'button[class*="close" i]',
        'button[class*="dismiss" i]',
        'button[aria-label*="close" i]',
        'button[title*="close" i]',
        'a[class*="close" i]',
        'span[class*="close" i]',
        '[class*="cookie-banner" i]',
        '[id*="cookie-banner" i]',
        '[class*="cookie-consent" i]',
        '[id*="cookie-consent" i]',
        '[class*="newsletter" i]',
        '[class*="subscribe" i]',
        '[class*="popup" i]',
        '[class*="modal" i]',
        '[class*="overlay" i]',
        '[class*="dialog" i]',
        '[role="dialog"]',
        '[role="alertdialog"]',
    ];
    for (const selector of commonSelectors.slice(0, 6)) {
        const closeButtons = document.querySelectorAll(selector);
        for (const button of closeButtons) {
            if (isVisible(button)) {
                try {
                    button.click();
                    await new Promise(resolve => setTimeout(resolve, 100));
                }
                catch {
                    // Ignore errors when clicking close buttons
                }
            }
        }
    }
    const removeOverlays = () => {
        const allElements = document.querySelectorAll('*');
        for (const elem of allElements) {
            const style = window.getComputedStyle(elem);
            const zIndex = Number.parseInt(style.zIndex);
            const position = style.position;
            const backgroundColor = style.backgroundColor || '';
            const opacity = Number.parseFloat(style.opacity || '1');
            const isLargeElement = elem instanceof HTMLElement &&
                (elem.offsetWidth > window.innerWidth * 0.5 || elem.offsetHeight > window.innerHeight * 0.5);
            if (isVisible(elem) &&
                (zIndex > 999 || position === 'fixed' || position === 'absolute') &&
                (isLargeElement || backgroundColor.includes('rgba') || opacity < 1)) {
                elem.remove();
            }
        }
        for (const selector of commonSelectors) {
            const elements = document.querySelectorAll(selector);
            elements.forEach(element => {
                if (isVisible(element)) {
                    element.remove();
                }
            });
        }
    };
    const removeFixedElements = () => {
        const elements = document.querySelectorAll('*');
        elements.forEach(element => {
            const style = window.getComputedStyle(element);
            if ((style.position === 'fixed' || style.position === 'sticky') && isVisible(element)) {
                element.remove();
            }
        });
    };
    removeOverlays();
    removeFixedElements();
    document.body.style.marginRight = '0px';
    document.body.style.paddingRight = '0px';
    document.body.style.overflow = 'auto';
    document.body.scrollIntoView(false);
    await new Promise(resolve => setTimeout(resolve, 50));
})

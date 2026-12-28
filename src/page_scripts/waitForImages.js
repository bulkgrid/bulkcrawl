// Adapted from Bulkgrid contentEnhancers.ts::waitForImages
(async (timeoutMs) => {
    const images = Array.from(document.querySelectorAll('img'));
    const imagePromises = [];
    for (const img of images) {
        // Skip images that are already loaded or errored
        if (img.complete) {
            continue;
        }
        // Create a promise that resolves when the image loads or errors
        const imagePromise = new Promise(resolve => {
            const timeoutId = setTimeout(() => {
                resolve(); // Resolve on timeout to avoid hanging
            }, timeoutMs);
            const onLoad = () => {
                clearTimeout(timeoutId);
                resolve();
            };
            const onError = () => {
                clearTimeout(timeoutId);
                resolve(); // Resolve on error - image failed to load but we continue
            };
            img.addEventListener('load', onLoad, { once: true });
            img.addEventListener('error', onError, { once: true });
            // If image is already complete, resolve immediately
            if (img.complete) {
                clearTimeout(timeoutId);
                resolve();
            }
        });
        imagePromises.push(imagePromise);
    }
    // Wait for all images with a timeout
    await Promise.all(imagePromises);
    return {
        total: images.length,
        success: images.filter(img => img.complete && img.naturalHeight > 0).length,
        errors: images.filter(img => img.complete && img.naturalHeight === 0).length,
    };
})

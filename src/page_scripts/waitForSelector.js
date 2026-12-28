((selector, state, timeoutMs) => {
    const matches = element => {
        if (state === "attached") return !!element;
        if (state === "detached") return !element;
        if (!element) return state === "hidden";
        const rect = element.getBoundingClientRect();
        const style = getComputedStyle(element);
        const visible = rect.width > 0 && rect.height > 0 &&
            style.visibility !== "hidden" && style.display !== "none";
        return state === "visible" ? visible : !visible;
    };
    let target = document.querySelector(selector);
    if (matches(target)) return true;
    return new Promise(resolve => {
        const geometry = state === "visible" || state === "hidden";
        const resize = geometry && typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => check()) : null;
        const finish = result => {
            observer.disconnect();
            resize?.disconnect();
            if (geometry) {
                document.removeEventListener("animationend", check, true);
                document.removeEventListener("transitionend", check, true);
            }
            clearInterval(interval);
            clearTimeout(timer);
            resolve(result);
        };
        // While a simple selector is absent, only the attributes it names
        // can make it match. Restrict parsing to literal HTML attributes.
        // Escapes, namespaces, pseudo-classes and XML keep the full observer.
        const attrs = new Set();
        const skeleton = selector.replace(
            /\[([a-z][a-z0-9_-]*)(?:=(?:"[\w -]*"|'[\w -]*'|[\w-]+))?\]/g,
            (_, name) => { attrs.add(name); return 'x'; }
        );
        const simple = document.contentType === 'text/html' && /^[a-zA-Z0-9_#.> -]+$/.test(skeleton);
        const full = {subtree: true, childList: true, attributes: true, characterData: true};
        const absent = {subtree: true, childList: true};
        if (skeleton.includes('.')) attrs.add('class');
        if (skeleton.includes('#')) attrs.add('id');
        if (attrs.size) absent.attributeFilter = Array.from(attrs);
        const observe = () => observer.observe(document, simple && !target ? absent : full);
        const check = () => {
            const current = document.querySelector(selector);
            if (matches(current)) return finish(true);
            if (target !== current) {
                resize?.disconnect();
                const switchMode = simple && (!current || !target);
                target = current;
                if (switchMode) observe();
                if (target) resize?.observe(target);
            }
        };
        const observer = new MutationObserver(check);
        observe();
        // A stylesheet can give an existing element dimensions without
        // mutating the DOM. Follow replacements and keep a fallback for
        // changes such as pseudo-classes that do not resize anything.
        if (target) resize?.observe(target);
        if (geometry) {
            document.addEventListener("animationend", check, true);
            document.addEventListener("transitionend", check, true);
        }
        const interval = setInterval(check, 50);
        const timer = setTimeout(() => finish(false), timeoutMs);
    });
})

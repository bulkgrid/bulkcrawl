// Optional diagnostics following Bulkgrid's UndetectedAdapter console capture.
(() => {
  if (window.__bulkcrawlConsole) return;
  const messages = window.__bulkcrawlConsole = [];
  const append = (type, text, stack) => {
    if (messages.length >= 500) return;
    messages.push({type, text: String(text).slice(0, 10000), timestamp: Date.now() / 1000,
      ...(stack ? {stack: String(stack).slice(0, 10000)} : {})});
  };
  for (const type of ['log', 'info', 'warn', 'error', 'debug']) {
    const original = console[type];
    console[type] = function(...args) {
      try {
        append(type, args.map(value => {
          try { return typeof value === 'object' ? JSON.stringify(value) : String(value); }
          catch { return '[Object]'; }
        }).join(' '));
      } catch {}
      return Reflect.apply(original, this, args);
    };
  }
  addEventListener('error', event => append('error', event.message, event.error?.stack));
  addEventListener('unhandledrejection', event => append('error', event.reason ?? 'Unhandled Promise Rejection'));
})();

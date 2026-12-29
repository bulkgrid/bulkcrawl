'use strict';
const api = require('./api.cjs');
exports.BulkcrawlCloud = api.BulkcrawlCloud;
exports.SelfHosted = api.SelfHosted;
exports.BulkcrawlError = api.BulkcrawlError;

// Remote clients never initialize the native engine.
let binding;
function addon() {
  return binding ??= require('./bulkcrawl.node');
}

const hookApi = require('./hooks.cjs');
async function nativeCall(promise) {
  try { return await promise; } catch(error) {
    const match=/^Memory usage exceeded threshold for ([\d.]+) seconds$/.exec(error.message);
    if(match)throw new exports.CrawlMemoryPressureError(Number(match[1]));
    throw error;
  }
}

async function* streamBatch(urls, options) {
  const { stream, concurrency = options.__memory?.maxSessionPermit ?? 80, abortSignal, hooks, __chunkEstimator, __extract, ...crawl } = options;
  if (abortSignal?.aborted || urls.length === 0) {
    return;
  }
  if (!Number.isSafeInteger(concurrency) || concurrency < 1 || concurrency > 0xffffffff) {
    throw new RangeError('Concurrency must be a positive integer');
  }
  const bridge = hookApi.startBridge(addon(), hooks, undefined, __chunkEstimator, __extract);
  let batch;
  try { batch = await (bridge?.session ?? addon()).startBatch(urls, JSON.stringify(crawl), concurrency); }
  catch(error) { await bridge?.close(); throw error; }
  const cancel = () => batch.cancel();
  abortSignal?.addEventListener('abort', cancel, { once: true });
  try {
    while (!abortSignal?.aborted) {
      const result = await nativeCall(batch.nextJson());
      if (result == null || abortSignal?.aborted) {
        return;
      }
      yield JSON.parse(result);
    }
  } finally {
    abortSignal?.removeEventListener('abort', cancel);
    try { await batch.close(); } finally { await bridge?.close(); }
  }
}

class BulkCrawl {
  #remote;
  #networkPolicy;
  async close() { await this._state?.closeIdle(); }
  constructor(config = {}) {
    if (config && typeof config === 'object' &&
        ['apiUrl', 'apiKey', 'mode', 'timeoutMs'].some(key => Object.hasOwn(config, key))) {
      this.#remote = new api.Remote(config);
      return;
    }
    this._state = new (addon().ClientState)();
    if(config && typeof config === 'object' && config.chunking) {
      this._defaultChunkEstimator=config.chunking.estimator;
      config={...config,chunking:{...config.chunking}};
      delete config.chunking.estimator;
    }
    if(config && typeof config === 'object' && typeof config.extraction?.strategy?.run === 'function') {
      this._defaultExtractor=config.extraction.strategy.run.bind(config.extraction.strategy);
      config={...config,extraction:{...config.extraction,strategy:{...config.extraction.strategy,__callback:true}}};
      delete config.extraction.strategy.run;
    }
    this._config = addon().loadConfigJson(JSON.stringify(config));
    this.#networkPolicy = JSON.parse(addon().configOptionsJson(this._config, '{}')).networkPolicy;
  }

  static fromConfigFile(filePath) { return new BulkCrawl(filePath); }

  async scrape(url, { formats = ['markdown'], ...options } = {}) {
    if (this.#remote) return this.#remote.scrape(url, { formats, ...options });
    return this.crawlUrl(url, { formats, ...options });
  }

  async crawl(url, { maxPages = 20, maxDepth = 2, formats = ['markdown'], ...options } = {}) {
    if (!Number.isSafeInteger(maxPages) || maxPages < 1 ||
        !Number.isSafeInteger(maxDepth) || maxDepth < 0) throw new RangeError('Invalid crawl limits');
    if (this.#remote) return this.#remote.crawl(url, { maxPages, maxDepth, formats, ...options });
    const stream = await this.crawlDeep(url, {
      maxPages, maxDepth, restrictToStartPath: true, stream: true,
      crawlOptions: { respectRobotsTxt: true, formats, ...options },
    });
    const pages = [];
    for await (const page of stream) {
      pages.push(page);
      if (pages.length === maxPages) break;
    }
    return { success: pages.length > 0 && pages.every(p => p.success), pages, maxPages, maxDepth };
  }

  _options(options) {
    if (this.#remote) throw new TypeError('Native operation requires a local BulkCrawl instance');
    const {hooks, abortSignal, ...serializable} = options ?? {};
    const strategy=serializable.extraction?.strategy;
    const extract=serializable.extraction == null ? this._defaultExtractor : (typeof strategy?.run==='function' ? strategy.run.bind(strategy) : undefined);
    if(strategy && typeof strategy.run==='function') {
      serializable.extraction={...serializable.extraction,strategy:{...strategy,__callback:true}};
      delete serializable.extraction.strategy.run;
    }
    const estimator=serializable.chunking == null ? this._defaultChunkEstimator : serializable.chunking.estimator;
    if(serializable.chunking) {serializable.chunking={...serializable.chunking};delete serializable.chunking.estimator;}
    const merged = JSON.parse(addon().configOptionsJson(this._config, JSON.stringify(serializable)));
    if(hooks !== undefined)merged.hooks=hooks;
    if(abortSignal !== undefined)merged.abortSignal=abortSignal;
    if(estimator !== undefined)merged.__chunkEstimator=estimator;
    if(extract !== undefined)merged.__extract=extract;
    merged.__clientId = this._state.id;
    return merged;
  }

  crawlMany(urls, options = {}) {
    options=this._options(options);
    const results = streamBatch(urls, options);
    return options.stream ? results : Array.fromAsync(results);
  }

  async crawlDeep(rootUrl, options) {
    const { stream = false, urlScorers, ...input } = options;
    const { hooks, abortSignal, __chunkEstimator, __extract, ...crawlOptions } = this._options(input.crawlOptions ?? {});
    abortSignal?.throwIfAborted();
    input.crawlOptions = crawlOptions;
    async function* results() {
      const bridge = hookApi.startBridge(addon(), hooks, urlScorers, __chunkEstimator, __extract);
      let batch;
      try { batch = await (bridge?.session ?? addon()).startDeep(rootUrl, JSON.stringify(input)); }
      catch(error) { await bridge?.close(); throw error; }
      const cancel = () => batch.cancel();
      abortSignal?.addEventListener('abort', cancel, { once: true });
      try {
        abortSignal?.throwIfAborted();
        let value;
        while ((value = await nativeCall(batch.nextJson())) != null) {
          abortSignal?.throwIfAborted();
          yield JSON.parse(value);
        }
        abortSignal?.throwIfAborted();
      } finally {
        abortSignal?.removeEventListener('abort', cancel);
        try { await batch.close(); } finally { await bridge?.close(); }
      }
    }
    return stream ? results() : Array.fromAsync(results());
  }

  async smartCrawl(rootUrl, options) {
    const input={...options,crawl:{...options.crawl}};
    const {hooks,__chunkEstimator,__extract,...crawl}=this._options(input.crawl.crawlOptions ?? {});
    input.crawl.crawlOptions=crawl;
    async function* results() {
      const bridge=hookApi.startBridge(addon(),hooks,undefined,__chunkEstimator,__extract);
      let batch;
      try {
        batch=await (bridge?.session ?? addon()).startSmart(rootUrl,JSON.stringify(input));
        let value;
        while((value=await nativeCall(batch.nextJson()))!=null)yield JSON.parse(value);
      } finally {try {await batch?.close();} finally {await bridge?.close();}}
    }
    return input.stream ? results() : Array.fromAsync(results());
  }

  async seedUrls(domain, options = {}) { return (await this.seedUrlsWithStats(domain, options)).seeds; }
  async seedUrlsWithStats(domain, options = {}) {
    if (this.#remote) throw new TypeError('Seeding requires a local BulkCrawl instance');
    const networkPolicy = this.#networkPolicy === 'public'
      ? 'public' : options?.networkPolicy ?? this.#networkPolicy;
    return JSON.parse(await addon().seedDomainJson(domain, JSON.stringify({ ...options, networkPolicy })));
  }

  async map(url, options = {}) {
    if (this.#remote) return this.#remote.map(url, options);
    const { abortSignal, ...input } = options;
    abortSignal?.throwIfAborted();
    const request = new (addon().MapRequest)();
    const cancel = () => request.cancel();
    abortSignal?.addEventListener('abort', cancel, { once: true });
    try {
      return JSON.parse(await request.run(url, JSON.stringify(input)));
    } catch (error) {
      abortSignal?.throwIfAborted();
      throw error;
    } finally {
      abortSignal?.removeEventListener('abort', cancel);
    }
  }

  async crawlUrl(url, options = {}) {
    options=this._options(options);
    if (!options || Object.keys(options).some(key => !['networkPolicy','respectRobotsTxt','crawlDelayMs','pacingMinMs','pacingMaxMs','stealth','fetchSslCertificate','__repository','captureNetworkRequests','captureConsoleMessages','waitUntil','processIframes','blockAds','blockMedia','managedBrowser','location','waitForImages','removeConsentPopups','removeOverlayElements','bodyVisibilityBehavior','cssSelector','useLlmsTxt','markdown','filter','userQuery','extraction','__extract','chunking', '__chunkEstimator', 'captureMhtml', 'virtualScroll', '__clientId', 'abortSignal', '__memory', 'pdf', 'screenshot', 'headers', 'userAgent', 'hooks', 'formats', 'timeout', 'waitAfterLoad', 'waitForSelector', 'useInteractions', 'actions', 'includeTags', 'excludeTags', 'proxy', 'useHttp', 'httpOnly', 'deferChallengeToProxy'].includes(key))) {
      throw new TypeError('Unsupported browser crawl options');
    }
    const {hooks, abortSignal, __chunkEstimator, __extract, ...crawl} = options;
    abortSignal?.throwIfAborted();
    const bridge = hookApi.startBridge(addon(), hooks, undefined, __chunkEstimator, __extract);
    if(!bridge && !abortSignal)return JSON.parse(await nativeCall(addon().crawlUrlJson(url, JSON.stringify(crawl))));
    let batch;
    const cancel=()=>batch?.cancel();
    try {
      batch=await (bridge?.session ?? addon()).startBatch([url],JSON.stringify(crawl),1);
      abortSignal?.addEventListener('abort',cancel,{once:true});
      if(abortSignal?.aborted)cancel();
      const value=await nativeCall(batch.nextJson());
      abortSignal?.throwIfAborted();
      return JSON.parse(value);
    } finally {
      abortSignal?.removeEventListener('abort',cancel);
      try { await batch?.close(); } finally { await bridge?.close(); }
    }
  }
}

for(const name of ['registerHook','registerHooks','clearHooks','getHookHandlers','mergeHooks']) {
  BulkCrawl.prototype[name] = hookApi[name];
}
exports.BulkCrawl = BulkCrawl;
// Keep existing 0.1.0 applications working when they pick up the new Linux binary.
exports.bulkcrawl = BulkCrawl;
exports.isBrowserChallenge = block => addon().isBrowserChallenge(JSON.stringify(block ?? null));
exports.CrawlMemoryPressureError = class CrawlMemoryPressureError extends Error {
  constructor(waitSeconds) {
    super(`Memory usage exceeded threshold for ${waitSeconds} seconds`);
    this.name = 'CrawlMemoryPressureError';
  }
};

exports.fetchTextContent = async (url, options = {}) => {
  const { abortSignal, ...input } = options;
  if (input.publicOnly && input.proxy) {
    throw new Error('Public address validation cannot be combined with a proxy');
  }
  if (input.maxResponseBytes !== undefined &&
      (!Number.isSafeInteger(input.maxResponseBytes) || input.maxResponseBytes <= 0)) {
    throw new Error('maxResponseBytes must be a positive safe integer');
  }
  abortSignal?.throwIfAborted();
  const request = new (addon().FetchRequest)();
  const cancel = () => request.cancel();
  abortSignal?.addEventListener('abort', cancel, { once: true });
  try {
    return JSON.parse(await request.run(url, JSON.stringify(input)));
  } catch (error) {
    abortSignal?.throwIfAborted();
    throw error;
  } finally {
    abortSignal?.removeEventListener('abort', cancel);
  }
};

exports.normalizeUrl = (input, options = {}) => addon().normalizeUrl(input, JSON.stringify(options));
exports.normalizeIdentityUrl = (input, options = {}) => addon().normalizeIdentityUrl(input, options.base);
exports.getQuerylessUrl = (...args) => addon().getQuerylessUrl(...args);
exports.isCrawlableContentUrl = (...args) => addon().isCrawlableContentUrl(...args);
exports.generateContentHash = (...args) => addon().generateContentHash(...args);
exports.matchesUrlPathFilters = (...args) => addon().matchesUrlPathFilters(...args);
exports.isUrlWithinCrawlScope = options => addon().isUrlWithinCrawlScope(JSON.stringify(options));
exports.summarizePathHierarchy = (urls, options = {}) => JSON.parse(addon().summarizePathsJson(urls, JSON.stringify(options)));
exports.buildConditionalHeaders = meta => {
  if (!meta) return undefined;
  const headers = {};
  if (meta.etag) headers['If-None-Match'] = meta.etag;
  if (meta.lastModified) headers['If-Modified-Since'] = meta.lastModified;
  return headers;
};
exports.extractConditionalResponseMeta = response => ({
  etag: response.headers.get('ETag'),
  lastModified: response.headers.get('Last-Modified'),
});

// Native HTTP agents are owned by individual requests, not a global proxy pool.
exports.closeProxyDispatchers = async () => {};

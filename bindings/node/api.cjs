'use strict';
const { version } = require('./package.json');
const { setTimeout: sleep } = require('node:timers/promises');

class BulkcrawlError extends Error {
  constructor(code, message, response) {
    super(message);
    this.name = 'BulkcrawlError';
    this.code = code;
    this.status = response?.status;
    this.requestId = response?.headers.get('x-request-id') ?? undefined;
    this.retryAfter = response?.headers.get('retry-after') ?? undefined;
  }
}

function duration(ms) {
  if (!Number.isSafeInteger(ms) || ms < 1 || ms > 2147483647) {
    throw new TypeError('Expected a positive timeout in milliseconds');
  }
  return ms;
}

function segment(id) {
  if (typeof id !== 'string' || !id || id === '.' || id === '..')
    throw new TypeError('Invalid resource ID');
  return encodeURIComponent(id);
}

class Transport {
  #base;
  #key;
  #timeout;

  constructor(baseUrl, apiKey, timeoutMs) {
    let url;
    try {
      url = new URL(baseUrl);
    } catch {
      throw new TypeError('Invalid base URL');
    }
    const local = ['127.0.0.1', 'localhost', '[::1]'].includes(url.hostname);
    if (
      url.username ||
      url.password ||
      url.href !== url.origin + '/' ||
      !(url.protocol === 'https:' || (local && url.protocol === 'http:'))
    ) {
      throw new TypeError('Expected an HTTPS origin or loopback HTTP origin');
    }
    if (apiKey !== undefined && (typeof apiKey !== 'string' || !/^[!-~]+$/.test(apiKey))) {
      throw new TypeError('Invalid API key');
    }
    this.#base = url.origin;
    this.#key = apiKey;
    this.#timeout = duration(timeoutMs);
  }

  async request(method, path, body, { signal } = {}, raw = false) {
    const headers = { 'user-agent': `bulkcrawl-node/${version}` };
    if (this.#key !== undefined) headers['x-api-key'] = this.#key;
    if (body !== undefined) headers['content-type'] = 'application/json';
    const wire = JSON.stringify(body);
    const deadline = AbortSignal.timeout(this.#timeout);
    const limit = signal ? AbortSignal.any([signal, deadline]) : deadline;
    try {
      const response = await fetch(this.#base + path, {
        method,
        headers,
        body: wire,
        signal: limit,
        redirect: 'manual',
        credentials: 'omit',
      });
      if (!response.ok) {
        const data = await response.json().catch(() => undefined);
        throw new BulkcrawlError(
          typeof data?.code === 'string' ? data.code : 'HTTP_ERROR',
          'API returned HTTP ' + response.status,
          response,
        );
      }
      if (raw) return await response.text();
      const value = await response.json();
      if (!value || Array.isArray(value) || typeof value !== 'object') throw new SyntaxError();
      return value;
    } catch (error) {
      if (signal?.aborted) throw signal.reason;
      if (deadline.aborted) throw new BulkcrawlError('TIMEOUT', 'Request timed out');
      if (error instanceof BulkcrawlError) throw error;
      if (error instanceof SyntaxError)
        throw new BulkcrawlError('INVALID_RESPONSE', 'Invalid JSON response');
      throw new BulkcrawlError('CONNECTION', 'Request failed');
    }
  }
}

class BulkcrawlCloud {
  #http;
  constructor({
    baseUrl = 'https://bulkgrid.com',
    apiKey = process.env.BULKGRID_API_KEY,
    timeoutMs = 60000,
  } = {}) {
    if (!apiKey) throw new TypeError('A Bulkgrid API key is required');
    this.#http = new Transport(baseUrl, apiKey, timeoutMs);
  }
  async #run(method, path, body, options) {
    const run = await this.#http.request(method, '/api/v1/' + path, body, options);
    if (!run.id || typeof run.id !== 'string' || typeof run.status !== 'string') {
      throw new BulkcrawlError('INVALID_RESPONSE', 'Invalid run response');
    }
    return run;
  }
  crawl(input, options) {
    return this.#run('POST', 'crawl', { ...input, type: 'crawl' }, options);
  }
  deepCrawl(input, options) {
    return this.#run('POST', 'deep-crawl', { ...input, type: 'deep_crawl' }, options);
  }
  map(input, options) {
    return this.#run('POST', 'map', { ...input, type: 'map' }, options);
  }
  extract(input, options) {
    return this.#run('POST', 'extract', { ...input, type: 'extract' }, options);
  }
  getRun(runId, options) {
    return this.#run('GET', 'runs/' + segment(runId), undefined, options);
  }
  cancelRun(runId, options) {
    return this.#http.request(
      'POST',
      '/api/v1/runs/' + segment(runId) + '/cancel',
      undefined,
      options,
    );
  }
  listResults(runId, { page = 1, limit = 50, signal } = {}) {
    if (![page, limit].every((n) => Number.isSafeInteger(n) && n > 0))
      throw new TypeError('Invalid pagination');
    const query = new URLSearchParams({ page: String(page), limit: String(limit) });
    return this.#http.request(
      'GET',
      '/api/v1/runs/' + segment(runId) + '/results?' + query,
      undefined,
      { signal },
    );
  }
  getResultContent(runId, resultId, { type = 'markdown', signal } = {}) {
    const path = '/api/v1/runs/' + segment(runId) + '/results/' + segment(resultId) + '/content?';
    return this.#http.request(
      'GET',
      path + new URLSearchParams({ type }),
      undefined,
      { signal },
      true,
    );
  }
  async waitForRun(runId, { timeoutMs = 120000, intervalMs = 1000, signal } = {}) {
    const deadline = AbortSignal.timeout(duration(timeoutMs));
    const limit = signal ? AbortSignal.any([signal, deadline]) : deadline;
    duration(intervalMs);
    try {
      while (true) {
        const run = await this.getRun(runId, { signal: limit });
        if (['completed', 'failed', 'cancelled'].includes(run.status)) return run;
        await sleep(intervalMs, undefined, { signal: limit });
      }
    } catch (error) {
      if (signal?.aborted) throw signal.reason;
      if (deadline.aborted)
        throw new BulkcrawlError('WAIT_TIMEOUT', 'Polling expired. Resume with run ID ' + runId);
      throw error;
    }
  }
}

class SelfHosted {
  #http;
  constructor({
    baseUrl = 'http://127.0.0.1:8080',
    apiKey = process.env.BULKCRAWL_API_KEY,
    timeoutMs = 190000,
  } = {}) {
    this.#http = new Transport(baseUrl, apiKey, timeoutMs);
  }
  health(options) {
    return this.#http.request('GET', '/health', undefined, options);
  }
  scrape(input, options) {
    return this.#http.request('POST', '/v1/scrape', input, options);
  }
  crawl(input, options) {
    return this.#http.request('POST', '/v1/crawl', input, options);
  }
  map(input, options) {
    return this.#http.request('POST', '/v1/map', input, options);
  }
}

exports.BulkcrawlCloud = BulkcrawlCloud;
exports.SelfHosted = SelfHosted;
exports.BulkcrawlError = BulkcrawlError;

function checkKeys(options, allowed) {
  for (const key of Object.keys(options)) {
    if (!allowed.includes(key)) throw new TypeError('Unsupported remote option: ' + key);
  }
}

function checkFormats(formats) {
  if (!Array.isArray(formats) || !formats.length ||
      formats.some(f => !['markdown', 'text', 'rawHtml', 'cleanHtml', 'links'].includes(f)))
    throw new TypeError('Invalid output formats');
}

// Keep the two wire protocols behind a single completed-result interface.
class Remote {
  #server;
  #cloud;
  constructor(options) {
    checkKeys(options, ['apiUrl', 'apiKey', 'mode', 'timeoutMs']);
    const { apiUrl, apiKey, mode, timeoutMs } = options;
    if (mode !== undefined && !['cloud', 'server'].includes(mode)) throw new TypeError('Invalid mode');
    const hasUrl = Object.hasOwn(options, 'apiUrl');
    if (hasUrl && !apiUrl) throw new TypeError('An API URL is required');
    if (mode === 'server' || (hasUrl && mode !== 'cloud')) {
      this.#server = new SelfHosted({ baseUrl: apiUrl, apiKey, timeoutMs });
    } else {
      if (!apiKey && (hasUrl || mode !== 'cloud')) throw new TypeError('An explicit API key is required');
      this.#cloud = new BulkcrawlCloud({ baseUrl: apiUrl, apiKey, timeoutMs });
    }
  }
  async #finish(run, request) {
    const done = await this.#cloud.waitForRun(run.id, request);
    if (done.status !== 'completed')
      throw new BulkcrawlError('RUN_FAILED', 'Cloud run ' + run.id + ' ' + done.status);
    return done;
  }
  async #pages(run, formats, maxPages, request) {
    await this.#finish(run, request);
    const pages = [];
    for (let page = 1; pages.length < maxPages; page++) {
      const { results, total } = await this.#cloud.listResults(run.id, { page, limit: 50, ...request });
      if (!Array.isArray(results) || !Number.isSafeInteger(total) || total < 0 ||
          (!results.length && total > pages.length))
        throw new BulkcrawlError('INVALID_RESPONSE', 'Invalid cloud results');
      for (const row of results) {
        if (!row?.url || !row.id) throw new BulkcrawlError('INVALID_RESPONSE', 'Missing page URL or ID');
        if (row.error_message || row.status_code >= 400) {
          pages.push({ url: row.url, success: false, data: null, error: {
            code: 'CRAWL_ERROR', message: row.error_message || 'HTTP ' + row.status_code,
            statusCode: row.status_code,
          } });
        } else {
          const data = { status: row.status_code, redirectedUrl: row.final_url || row.url, metadata: row.metadata };
          for (const type of formats) {
            if (type === 'links') {
              data.links = row.links ?? [];
              continue;
            }
            const content = await this.#cloud.getResultContent(run.id, row.id, { type, ...request });
            data[type] = { content, contentLength: content.length, wordCount: content.match(/\S+/gu)?.length ?? 0 };
          }
          pages.push({ url: row.url, success: true, data });
        }
        if (pages.length === maxPages) break;
      }
      if (pages.length >= total) break;
    }
    return pages;
  }
  async scrape(url, { abortSignal: signal, ...options }) {
    checkFormats(options.formats);
    if (this.#server) return this.#server.scrape({ url, options }, { signal });
    checkKeys(options, ['formats', 'waitForSelector', 'waitAfterLoad', 'timeout']);
    const run = await this.#cloud.crawl({ urls: [url], options }, { signal });
    const [page] = await this.#pages(run, options.formats, 1, { signal });
    if (!page) throw new BulkcrawlError('INVALID_RESPONSE', 'Cloud scrape returned no page');
    return page;
  }
  async crawl(url, { maxPages, maxDepth, abortSignal: signal, ...options }) {
    checkFormats(options.formats);
    if (this.#server) return this.#server.crawl({ url, options, maxPages, maxDepth }, { signal });
    if (maxDepth === 0) {
      const page = await this.scrape(url, { ...options, abortSignal: signal });
      return { success: page.success, pages: [page], maxPages, maxDepth };
    }
    checkKeys(options, ['formats', 'waitForSelector', 'waitAfterLoad', 'timeout']);
    const config = { maxPages, maxDepth, restrictToStartPath: true };
    const run = await this.#cloud.deepCrawl({ url, config, options }, { signal });
    const pages = await this.#pages(run, options.formats, maxPages, { signal });
    return { success: pages.length > 0 && pages.every(p => p.success), pages, maxPages, maxDepth };
  }
  async map(url, { abortSignal: signal, limit = 100, ...rest }) {
    if (!Number.isSafeInteger(limit) || limit < 1) throw new RangeError('Invalid link limit');
    const config = { limit, ...rest };
    if (this.#server) return this.#server.map({ url, ...config }, { signal });
    checkKeys(config, ['limit', 'search', 'timeout', 'includeSubdomains', 'ignoreQueryParameters']);
    const run = await this.#cloud.map({ url, config }, { signal });
    const { result_data: result } = await this.#finish(run, { signal });
    if (!Array.isArray(result?.links)) throw new BulkcrawlError('INVALID_RESPONSE', 'Missing map links');
    return result;
  }
}
exports.Remote = Remote;

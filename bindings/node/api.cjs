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
        throw new BulkcrawlError('WAIT_TIMEOUT', 'Polling expired. Resume with the same run ID.');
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

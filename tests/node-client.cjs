'use strict';
const assert = require('node:assert/strict');
const { BulkCrawl, BulkcrawlCloud, SelfHosted, BulkcrawlError } = require('@bulkgrid/bulkcrawl');

async function main() {
  const baseUrl = process.env.BULKCRAWL_FIXTURE_URL;
  const server = new SelfHosted({ baseUrl: process.env.BULKCRAWL_TEST_URL });
  const cloud = new BulkcrawlCloud({ baseUrl });
  const input = { url: baseUrl + '/docs', options: { browser: 'never', stealth: false } };
  assert.ok(!Object.keys(require.cache).some(path => path.endsWith('bulkcrawl.node')));
  assert.equal((await server.health()).status, 'ok');
  assert.match((await server.scrape(input)).data.markdown.content, /Inventory/);
  assert.equal((await server.crawl({ ...input, maxPages: 2, maxDepth: 1 })).pages.length, 2);
  await assert.rejects(server.map({ url: baseUrl }), { status: 403, code: 'TARGET_BLOCKED' });
  assert.ok(!Object.keys(require.cache).some(path => path.endsWith('bulkcrawl.node')));
  assert.throws(() => new BulkCrawl({ mode: 'cloud', apiUrl: baseUrl }));
  assert.throws(() => new BulkCrawl({ apiKey: undefined }));
  const hosted = new BulkCrawl({ mode: 'cloud', apiUrl: baseUrl, apiKey: process.env.BULKGRID_API_KEY });
  const rest = new BulkCrawl({ apiUrl: process.env.BULKCRAWL_TEST_URL });
  assert.match((await rest.scrape(input.url)).data.markdown.content, /Inventory/);
  assert.equal((await rest.crawl(input.url, { maxPages: 2, maxDepth: 1 })).pages.length, 2);
  await assert.rejects(rest.map(input.url), { status: 403 });
  const single = await hosted.scrape(baseUrl, { formats: ['markdown', 'links'] });
  assert.equal(single.data.markdown.content, '# Inventory 🦀');
  assert.equal(single.data.links[0].href, baseUrl);
  const deep = await hosted.crawl(baseUrl, { maxPages: 2 });
  assert.equal(deep.pages[1].error.statusCode, 404);
  assert.equal(deep.success, false);
  assert.equal((await hosted.crawl(baseUrl, { maxDepth: 0 })).pages.length, 1);
  assert.equal((await hosted.map(baseUrl)).links[0].url, baseUrl);
  await rest.close();
  await hosted.close();
  assert.ok(!Object.keys(require.cache).some(path => path.endsWith('bulkcrawl.node')));
  const native = new BulkCrawl({ networkPolicy: "local" });
  try {
    assert.match((await native.scrape(input.url)).data.markdown.content, /Inventory/);
    assert.equal((await native.crawl(input.url, { maxPages: 2, maxDepth: 1 })).pages.length, 2);
    const page = await native.crawlUrl(input.url, { httpOnly: true, useHttp: true, formats: ['markdown'] });
    assert.match(page.data.markdown.content, /Inventory/);
  } finally {
    await native.close();
  }
  assert.equal((await cloud.crawl({ urls: [baseUrl] })).id, 'run');
  assert.equal((await cloud.deepCrawl({ url: baseUrl })).status, 'pending');
  assert.equal((await cloud.map({ url: baseUrl })).status, 'pending');
  await cloud.extract({ urls: [baseUrl], query: 'title', schema: { type: 'object' } });
  for (const id of ['run', 'failed', 'cancelled']) {
    assert.equal((await cloud.waitForRun(id)).status, id === 'run' ? 'completed' : id);
  }
  assert.equal((await cloud.listResults('run', { page: 2, limit: 1 })).results[0].id, 'a/b');
  assert.equal(await cloud.getResultContent('run', 'a/b'), '# Inventory 🦀');
  assert.equal((await cloud.cancelRun('run')).success, true);
  await assert.rejects(cloud.waitForRun('pending', { timeoutMs: 100, intervalMs: 10 }), {
    code: 'WAIT_TIMEOUT',
  });
  await assert.rejects(cloud.getRun('limited'), (error) => {
    assert(error instanceof BulkcrawlError);
    assert.equal(error.status, 429);
    assert.equal(error.requestId, 'abc');
    assert.equal(error.retryAfter, '3');
    assert(!error.message.includes(process.env.BULKGRID_API_KEY));
    return true;
  });
  await assert.rejects(cloud.getRun('moved'), { status: 307 });
  await assert.rejects(cloud.getRun('bad'), { code: 'INVALID_RESPONSE' });
  await assert.rejects(cloud.getRun('run', { signal: AbortSignal.abort() }), {
    name: 'AbortError',
  });
  assert.throws(() => cloud.getRun('..'));
  for (const url of ['http://example.org', 'https://a:b@example.org', 'https://example.org/a']) {
    assert.throws(() => new BulkcrawlCloud({ baseUrl: url }));
  }
  console.log('Node SDK checks passed');
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});

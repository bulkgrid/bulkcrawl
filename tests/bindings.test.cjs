const assert = require('node:assert/strict');
const { createRequire } = require('node:module');
const { test } = require('node:test');
const requirePackage = createRequire(require.resolve('../bindings/node/package.json'));
const { BulkCrawl, normalizeUrl, generateContentHash, fetchTextContent } = requirePackage('@bulkgrid/bulkcrawl');

test('the 0.1.0 constructor is an alias for BulkCrawl', () => {
  assert.equal(requirePackage('@bulkgrid/bulkcrawl').bulkcrawl, BulkCrawl);
});

test('public challenge routing matches all access-block fixtures', () => {
  const { isBrowserChallenge } = requirePackage('@bulkgrid/bulkcrawl');
  for (const fixture of require('./access-contract.json')) {
    assert.equal(isBrowserChallenge(fixture.expected), fixture.challenge, fixture.name);
  }
  assert.equal(isBrowserChallenge(), false);
});

test('memory-pressure error preserves its public name and message', () => {
  const { CrawlMemoryPressureError } = requirePackage('@bulkgrid/bulkcrawl');
  for (const seconds of [0, 1.5, 30]) {
    const error = new CrawlMemoryPressureError(seconds);
    assert.ok(error instanceof Error);
    assert.ok(error instanceof CrawlMemoryPressureError);
    assert.equal(error.name, 'CrawlMemoryPressureError');
    assert.equal(error.message, `Memory usage exceeded threshold for ${seconds} seconds`);
  }
});

test('public Node entry point loads the native release addon', async () => {
  assert.equal(normalizeUrl('https://EXAMPLE.com/a#hash'), 'https://example.com/a');
  assert.equal(generateContentHash('abc'), 'ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad');
  assert.deepEqual(await new BulkCrawl().crawlMany([], { formats: ['rawHtml'] }), []);
});

test('native validation accepts status-only options before rejecting an invalid URL', async () => {
  const result = await new BulkCrawl().crawlUrl('invalid-url', { formats: [] });
  assert.equal(result.success, false);
  assert.equal(result.error.code, 'CRAWL_ERROR');
});

test('default content options reach native URL validation in single and empty batch calls', async () => {
  const client = new BulkCrawl();
  assert.equal((await client.crawlUrl('invalid-url')).error.code, 'CRAWL_ERROR');
  assert.deepEqual(await client.crawlMany([]), []);
});

test('public HTTP helper reaches native URL validation without opening a socket', async () => {
  await assert.rejects(fetchTextContent('invalid-url'), /relative URL without a base/);
  await assert.rejects(fetchTextContent('http://127.0.0.1/', { publicOnly: true }), /non-public network addresses/);
});

test('text output options reach native validation through the public entry', async () => {
  const client = new BulkCrawl();
  assert.equal((await client.crawlUrl('invalid-url', { formats: ['text'] })).error.code, 'CRAWL_ERROR');
  assert.deepEqual(await client.crawlMany([], { formats: ['text'] }), []);
});

test('deep crawl public entry preserves promised stream and empty batch shapes', async () => {
  const client = new BulkCrawl();
  assert.deepEqual(await client.crawlDeep('https://example.com/', { maxDepth: 2, maxPages: 0 }), []);
  assert.deepEqual(await client.crawlDeep('invalid-url', { maxDepth: 2 }), []);
  const pending = client.crawlDeep('https://example.com/', { maxDepth: 2, maxPages: 0, stream: true });
  assert.equal(typeof pending.then, 'function');
  const stream = await pending;
  assert.equal(stream[Symbol.asyncIterator](), stream);
  assert.deepEqual(await stream.next(), { value: undefined, done: true });
  assert.deepEqual(await client.crawlDeep('invalid-url', { maxDepth: 1, urlScorers: [] }), []);
  assert.deepEqual(await client.crawlDeep('invalid-url', { maxDepth: 1, seedOptions: {} }), []);
});

test('unsupported sources fail before seeding or starting a deep crawl', async () => {
  const client = new BulkCrawl();
  const seedOptions = { sources: ['search'] };
  assert.equal('seedSearch' in client, false);
  await assert.rejects(client.seedUrls('example.com', seedOptions), /Unknown seeding source/);
  await assert.rejects(client.crawlDeep('invalid-url', { maxDepth: 1, seedOptions }), /Unknown seeding source/);
  await client.close();
});

test('proxy options reach Rust validation without exposing credentials', async () => {
  const {BulkCrawl}=require('../bindings/node');
  const client=new BulkCrawl();
  const result=await client.crawlUrl('invalid-url',{proxy:{server:'http://127.0.0.1:12345',username:'fixture',password:'secret'}});
  assert.equal(result.success,false);
  await assert.rejects(client.crawlUrl('invalid-url',{proxy:{server:'http://fixture:secret@proxy.invalid'}}), error=>{
    assert.doesNotMatch(error.message,/fixture|secret/);return /Proxy server/.test(error.message);
  });
});

test('browser action options reach Rust through the public entry point', async () => {
  const result = await new BulkCrawl().crawlUrl('invalid-url', {
    useHttp: false, useInteractions: true, waitForSelector: '#ready',
    actions: [{type:'type',selector:'#input',text:'hello'}, {type:'press',key:'Enter'},
      {type:'evaluate',expression:'Promise.resolve()'}],
  });
  assert.equal(result.success, false);
  assert.equal(result.error.code, 'CRAWL_ERROR');
  assert.doesNotMatch(result.error.message, /unknown field|Unsupported/);
});

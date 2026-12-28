const assert = require('node:assert/strict');
const { test } = require('node:test');
const { once } = require('node:events');
const { createServer } = require('node:http');
const { gzipSync } = require('node:zlib');
const { fetchTextContent } = require('../bindings/node');

test('HTTP helper rejects invalid limits before IO', async () => {
  for (const maxResponseBytes of [0, -1, 1.5, Number.MAX_SAFE_INTEGER + 1]) {
    await assert.rejects(fetchTextContent('https://example.com/', { maxResponseBytes }),
      /maxResponseBytes must be a positive safe integer/);
  }
});

test('HTTP helper preserves caller abort reason', async () => {
  const reason = new Error('caller cancelled');
  await assert.rejects(fetchTextContent('https://example.com/', { abortSignal: AbortSignal.abort(reason) }),
    error => error === reason);
});

test('HTTP helper rejects public-only proxy combination', async () => {
  await assert.rejects(fetchTextContent('https://example.com/', { publicOnly: true, proxy: { server: 'http://proxy' } }),
    /Public address validation cannot be combined with a proxy/);
});

test('HTTP helper handles real redirects, failures, gzip and HEAD', async t => {
  const server = createServer((request, response) => {
    if (request.url === '/redirect') response.writeHead(302, { location: '/ok' }).end();
    else if (request.url === '/ok') response.writeHead(200, { 'content-type': 'text/plain' }).end('hello');
    else if (request.url === '/gzip') response.writeHead(200, { 'content-encoding': 'gzip' }).end(gzipSync('hello'));
    else response.writeHead(404).end('missing');
  });
  const listening = once(server, 'listening');
  server.listen(0, '127.0.0.1');
  await listening;
  t.after(() => new Promise(resolve => server.close(resolve)));
  const base = `http://127.0.0.1:${server.address().port}`;
  const redirected = await fetchTextContent(base + '/redirect');
  assert.equal(redirected.finalUrl, base + '/ok');
  assert.equal(redirected.content, 'hello');
  const manual = await fetchTextContent(base + '/redirect', { followRedirects: false });
  assert.equal(manual.status, 302);
  assert.equal(manual.headers.location, '/ok');
  assert.equal((await fetchTextContent(base + '/ok', { method: 'HEAD' })).content, '');
  const missing = await fetchTextContent(base + '/missing');
  assert.equal(missing.status, 404);
  assert.equal(missing.content, 'missing');
  assert.equal((await fetchTextContent(base + '/gzip', { maxResponseBytes: 5 })).content, 'hello');
  await assert.rejects(fetchTextContent(base + '/gzip', { maxResponseBytes: 4 }), /4 byte limit/);
});

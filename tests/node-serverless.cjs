'use strict';
// Run from an installed npm package with networking disabled except loopback.
const assert = require('node:assert/strict');
const { once } = require('node:events');
const { createServer } = require('node:http');
process.env.BULKCRAWL_CHROME_EXECUTABLE = '/missing/bulkcrawl-no-chrome';
const { BulkCrawl, bulkcrawl, fetchTextContent } = require('@bulkgrid/bulkcrawl');

async function main() {
  assert.equal(BulkCrawl, bulkcrawl);
  const local = new BulkCrawl({ networkPolicy: 'local', webCrawler: { httpOnly: true } });
  const guarded = new BulkCrawl({ networkPolicy: 'public', webCrawler: { httpOnly: true } });
  const requests = [];
  const pages = ['/article', '/ai', '/go', '/uk', '/v1', '/a', '/x/y'];
  const entries = [...pages, '/login', '/robots.txt', '/ai?print=1'];
  let origin;
  const server = createServer((req, res) => {
    requests.push(req.url);
    if (req.url === '/robots.txt') return res.end('Sitemap: ' + origin + '/index.xml\n');
    if (req.url === '/index.xml') {
      return res.end('<sitemapindex><sitemap><loc>' + origin + '/part.xml</loc></sitemap></sitemapindex>');
    }
    if (req.url === '/part.xml') {
      const urls = entries.map(path => `<url><loc>${origin}${path}</loc></url>`).join('');
      return res.end(`<urlset>${urls}</urlset>`);
    }
    if (req.url === '/article') {
      res.setHeader('content-type', 'text/html');
      return res.end('<main><h1>Inventory</h1><p>Fresh produce and delivery dates for this week.</p></main>');
    }
    res.writeHead(404);
    res.end();
  });
  server.listen(0, '127.0.0.1');
  await once(server, 'listening');
  origin = 'http://127.0.0.1:' + server.address().port;
  const seed = { sources: ['sitemap'], respectRobots: false };
  try {
    const urls = await local.seedUrls(origin, seed);
    assert.deepEqual(urls.map(item => item.url), pages.map(path => origin + path));
    const unfiltered = await local.seedUrls(origin, { ...seed, filterNonsenseUrls: false });
    assert.deepEqual(unfiltered.map(item => item.url), entries.map(path => origin + path));
    const page = await local.scrape(urls[0].url, { httpOnly: true });
    assert.equal(page.data?.fetchMode, 'http', JSON.stringify(page.error));
    assert.match(page.data.markdown.content, /Inventory/);
    const forced = await local.crawlUrl(urls[0].url, { useHttp: false, httpOnly: true });
    assert.equal(forced.data?.fetchMode, 'http', JSON.stringify(forced.error));
    requests.length = 0;
    await Promise.all([
      guarded.seedUrls(origin, { ...seed, networkPolicy: 'local' }),
      local.seedUrls(origin, { ...seed, networkPolicy: 'public' }),
      guarded.map(origin, { networkPolicy: 'public' }),
      fetchTextContent(origin, { networkPolicy: 'public' }),
    ].map(op => assert.rejects(op, /[Nn]etwork policy|restricted address/)));
    const blocked = await guarded.crawlUrl(origin + '/article', { networkPolicy: 'local', httpOnly: true });
    assert.equal(blocked.success, false);
    await guarded.crawlDeep(origin, {
      maxDepth: 0, seedOptions: { sources: ['llms_txt'], networkPolicy: 'local' },
      crawlOptions: { httpOnly: true },
    });
    const domain = origin.replace('127.0.0.1', 'localhost');
    const remote = await guarded.seedUrls(domain, { sources: ['llms_txt'], respectRobots: false });
    assert.deepEqual(remote, []);
    const mapped = await guarded.map(domain, { networkPolicy: 'public', timeout: 5000 });
    assert.deepEqual(mapped.links, []);
    assert.deepEqual(requests, [], 'public discovery contacted the private fixture');
    console.log('Chrome-free Node SDK checks passed', process.platform, process.arch,
      process.report.getReport().header.glibcVersionRuntime);
  } finally {
    server.closeAllConnections();
    server.close();
    await local.close();
    await guarded.close();
  }
}
main().catch(error => { console.error(error); process.exitCode = 1; });

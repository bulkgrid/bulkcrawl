const assert = require('node:assert/strict');
const { once } = require('node:events');
const { createServer } = require('node:http');
const { test } = require('node:test');
const { BulkCrawl } = require('../bindings/node');
process.env.PROXY = '';

test('a late selector reserves time for capture even without display frames', async () => {
  const source = require('node:fs').readFileSync(
    require.resolve('../src/page_scripts/readySnapshot.js'), 'utf8');
  for (const [remaining, elapsed, budget] of [[1500, 80, 250], [240, 40, 100], [100, 99, 0], [100, 110, 0]]) {
    let now = 0;
    const delays = [];
    const cancelled = [];
    const snapshot = require('node:vm').runInNewContext('(' + source + ')', {
      performance: { now: () => now },
      requestAnimationFrame: () => 1,
      cancelAnimationFrame: id => cancelled.push(id),
      setTimeout: (callback, ms) => {
        delays.push(ms);
        queueMicrotask(callback);
      },
    });
    const visible = Promise.resolve().then(() => { now += elapsed; return true; });
    assert.equal(await snapshot(visible, remaining), true);
    assert.deepEqual(delays, budget ? [budget] : []);
    assert.deepEqual(cancelled, budget ? [1] : []);
  }
});

test('captures the rendered DOM, final URL and main document status', async t => {
  const server = createServer((request, response) => {
    if (request.url === '/redirect') {
      response.writeHead(302, { location: '/rendered' }).end();
    } else if (request.url === '/rendered') {
      response
        .writeHead(200, { 'content-type': 'text/html' })
        .end('<html><body><p></p><script>document.querySelector("p").textContent = "dynamic"</script></body></html>');
    } else if (request.url === '/http-render') {
      response.writeHead(200, {'content-type':'text/html'}).end('<html><body><script>const p=document.createElement("p");p.textContent="HTTP fallback rendered";document.body.append(p)</script></body></html>');
    } else if (request.url === '/document-block') {
      response.writeHead(403, {'content-type':'text/html','x-fixture':'main-document'})
        .end('<html><body>Access denied<script src="/late.js"></script><iframe src="/rendered"></iframe></body></html>');
    } else if (request.url === '/late.js') {
      response.writeHead(200, {'content-type':'text/javascript','x-fixture':'script'}).end('window.loaded=true');
    } else if (request.url === '/content-regression') {
      response.writeHead(200, {'content-type':'text/html'}).end('<html><body><h3>1<!-- -->. <!-- -->Heading</h3><a href="https://example.com/visible">Visible</a><noscript><a href="https://example.com/fallback">Fallback</a></noscript></body></html>');
    } else if (request.url.startsWith('/tripadvisor-')) {
      const status = request.url.endsWith('-403') ? 403 : 200;
      const html = request.url.includes('-iframe-')
        ? '<iframe src="https://geo.captcha-delivery.com/interstitial/?secret=example"></iframe>'
        : '<p id="cmsg">Please enable JS and disable any ad blocker</p>';
      // Marker fixture only: never load the external CAPTCHA service.
      response.writeHead(status, {'content-type':'text/html', 'content-security-policy':"frame-src 'none'"})
        .end('<html><body>'+html+'</body></html>');
    } else if (request.url === '/challenge'  || request.url === '/rate-limit') {
      response.writeHead(request.url === '/rate-limit' ? 429 : 200, { 'content-type': 'text/html', 'retry-after': '30' })
        .end('<html><body>Checking your browser</body></html>');
    } else {
      response.writeHead(404, { 'content-type': 'text/html' }).end('<p>Missing</p>');
    }
  });
  const listening = once(server, 'listening');
  server.listen(0, '127.0.0.1');
  await listening;
  // Close test-owned connections so server teardown cannot delay client cleanup.
  t.after(() => new Promise(resolve => {server.closeAllConnections();server.close(resolve);}));
  const base = 'http://127.0.0.1:' + server.address().port;
  const crawler = new BulkCrawl();
  t.after(() => crawler.close());
  const options = { formats: ['rawHtml'], useHttp: false };
  const page = await crawler.crawlUrl(base + '/redirect', options);
  assert.equal(page.success, true, page.error?.message);
  assert.equal(page.url, base + '/redirect');
  assert.equal(page.data.redirectedUrl, base + '/rendered');
  assert.equal(page.data.status, 200);
  assert.match(page.data.rawHtml.content, /<p>dynamic<\/p>/);
  assert.equal(page.data.rawHtml.contentLength, page.data.rawHtml.content.length);
  const missing = await crawler.crawlUrl(base + '/missing', options);
  assert.equal(missing.success, false);
  assert.deepEqual(missing, { url: base + '/missing', success: false, data: null,
    error: { code: 'CRAWL_ERROR', message: 'Failed to fetch page: HTTP 404', statusCode: 404 } });

  const statusOnly = await crawler.crawlUrl(base + '/rendered', { ...options, formats: [] });
  assert.equal(statusOnly.success, true);
  assert.equal(statusOnly.data.status, 200);
  assert.equal(statusOnly.data.rawHtml, undefined);

  const defaultPage = await crawler.crawlUrl(base + '/rendered', {useHttp:false});
  assert.equal(defaultPage.success, true, defaultPage.error?.message);
  assert.equal(defaultPage.data.markdown.content, 'dynamic');
  assert.equal(defaultPage.data.cleanHtml.content, '<html><body><p>dynamic</p></body></html>');
  assert.equal(defaultPage.data.metadata.statusCode, 200);
  assert.equal(defaultPage.data.rawHtml, undefined);

  const textPage = await crawler.crawlUrl(base + '/rendered', { ...options, formats: ['text'] });
  assert.equal(textPage.success, true, textPage.error?.message);
  assert.deepEqual(textPage.data.text, { content: 'dynamic', contentLength: 7, wordCount: 1 });
  assert.equal(textPage.data.markdown, undefined);

  for (const path of ['/challenge', '/rate-limit']) {
    const blocked = await crawler.crawlUrl(base + path, options);
    assert.equal(blocked.success, false);
    assert.equal(blocked.error.code, 'CRAWL_BLOCKED');
    assert.equal(blocked.data.rawHtml, undefined);
    assert.equal(blocked.data.accessBlock.isBlocked, true);
    assert.equal(blocked.data.responseHeaders['retry-after'], '30');
  }

  const fallback=await crawler.crawlUrl(base+'/http-render',{useHttp:true,formats:['text']});
  assert.equal(fallback.success,true,fallback.error?.message);
  assert.equal(fallback.data.fetchMode,'browser');
  assert.equal(fallback.data.text.content,'HTTP fallback rendered');
  for(const stream of [false,true]) {
    const batch=await crawler.crawlMany([base+'/http-render',base+'/content-regression'],{useHttp:true,formats:['text'],concurrency:2,stream});
    const rows=stream?await Array.fromAsync(batch):batch;
    assert.equal(rows.length,2);
    assert.equal(rows.find(row=>row.url.endsWith('/http-render')).data.fetchMode,'browser');
    assert.equal(rows.find(row=>row.url.endsWith('/content-regression')).data.fetchMode,'http');
    assert.ok(rows.every(row=>row.success));
  }
  const httpOnly=await crawler.crawlUrl(base+'/http-render',{useHttp:true,httpOnly:true,formats:['rawHtml']});
  assert.equal(httpOnly.data.fetchMode,'http');assert.match(httpOnly.data.rawHtml.content,/document.createElement/);

  const documentBlock = await crawler.crawlUrl(base+'/document-block', {...options,waitAfterLoad:100});
  assert.equal(documentBlock.success, false);
  assert.equal(documentBlock.data.status, 403);
  assert.equal(documentBlock.data.responseHeaders['x-fixture'], 'main-document');

  const regression = await crawler.crawlUrl(base + '/content-regression', {...options, formats:['markdown','links']});
  assert.deepEqual(regression.data.metadata.headings,[{level:3,text:'1. Heading'}]);
  assert.equal(regression.success, true, regression.error?.message);
  assert.equal(regression.data.markdown.content, '### 1\\. Heading\n\n[Visible](https://example.com/visible)');
  assert.deepEqual(regression.data.links.map(link=>link.href), ['https://example.com/visible']);

  for (const kind of ['text', 'iframe']) for (const status of [200,403]) {
    const blocked = await crawler.crawlUrl(`${base}/tripadvisor-${kind}-${status}`, options);
    assert.equal(blocked.success, false);
    assert.equal(blocked.error.code, 'CRAWL_BLOCKED');
    assert.equal(blocked.data.accessBlock.statusCode, status);
    assert.ok(blocked.data.accessBlock.matchedSignals.includes(kind === 'text' ? 'datadome_js_check' : 'datadome_captcha'));
    assert.equal(blocked.data.rawHtml, undefined);
  }

  const urls = [base + '/redirect' , base + '/missing'];
  const results = await crawler.crawlMany(urls, { ...options, concurrency: 2 });
  assert.equal(results.find(item => item.url.endsWith('/redirect')).data.status, 200);
  assert.deepEqual(results.find(item => item.url.endsWith('/missing')), missing);
  const stream = crawler.crawlMany(urls, { ...options, concurrency: 1, stream: true });
  const first = await stream.next();
  assert.equal(first.done, false);
  await stream.return();
  assert.equal((await stream.next()).done, true);
});

test('supports batch and lazy stream results for the same input', async t => {
  const crawler = new BulkCrawl();
  t.after(() => crawler.close());
  const options = { formats: ['rawHtml'] };
  assert.deepEqual(await crawler.crawlMany([], options), []);
  const stream = crawler.crawlMany([], { ...options, stream: true });
  assert.equal(stream[Symbol.asyncIterator](), stream);
  assert.deepEqual(await stream.next(), { value: undefined, done: true });
});

test('retries a direct challenge through an authenticated proxy and preserves batch/stream behavior', async t => {
  const sockets=new Set();
  const direct=createServer((req,res)=>res.writeHead(403,{'content-type':'text/html'}).end('<html>Access denied</html>'));
  let authenticated=0;
  const proxy=createServer((req,res)=>{
    if(req.headers['proxy-authorization']!=='Basic '+Buffer.from('fixture:secret').toString('base64')) {
      res.writeHead(407,{'proxy-authenticate':'Basic realm="fixture"'}).end();return;
    }
    authenticated++;
    res.writeHead(200,{'content-type':'text/html','x-fixture':'proxy'}).end('<html><body><h1>Proxy content</h1></body></html>');
  });
  for(const server of [direct,proxy]){
    server.on('connection',socket=>{sockets.add(socket);socket.on('close',()=>sockets.delete(socket));});
    const listening=once(server,'listening');server.listen(0,'127.0.0.1');await listening;
  }
  t.after(async()=>{for(const socket of sockets)socket.destroy();await Promise.all([direct,proxy].map(server=>new Promise(resolve=>server.close(resolve))));});
  const crawler=new BulkCrawl();
  t.after(() => crawler.close());
  const url=`http://127.0.0.1:${direct.address().port}/listing`;
  const options={formats:['markdown'],useHttp:false};
  const blocked=await crawler.crawlUrl(url,options);
  assert.equal(blocked.success,false);assert.equal(blocked.data.status,403);
  // With PROXY unset, the caller chooses when to retry through a proxy.
  const proxied={...options,proxy:{server:`http://127.0.0.1:${proxy.address().port}`,username:'fixture',password:'secret'}};
  const result=await crawler.crawlUrl(url,proxied);
  assert.equal(result.success,true,result.error?.message);
  assert.equal(result.data.markdown.content,'# Proxy content');
  assert.equal(result.data.responseHeaders['x-fixture'],'proxy');
  for(const stream of [false,true]){
    const results=await crawler.crawlMany([url,url],{...proxied,stream,concurrency:2});
    const items=stream?await Array.fromAsync(results):results;
    assert.equal(items.length,2);assert.ok(items.every(item=>item.success && item.data.markdown.content==='# Proxy content'));
  }
  const deep=await crawler.crawlDeep(url,{maxDepth:0,maxPages:1,crawlOptions:proxied});
  assert.equal(deep.length,1);assert.equal(deep[0].success,true);
  assert.ok(authenticated>=6);
  // No proxy state or credentials may leak back into the next direct request.
  assert.equal((await crawler.crawlUrl(url,options)).success,false);
});

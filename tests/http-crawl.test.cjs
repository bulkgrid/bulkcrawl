const {test}=require('node:test');const assert=require('node:assert/strict');const {createServer}=require('node:http');const {once}=require('node:events');
process.env.PROXY = '';
// Test the HTTP contract without the separately tested automatic stealth retry.
const { BulkCrawl } = require('../bindings/node');
const client = () => new BulkCrawl({stealth:false});
test('HTTP crawl outputs, redirects, failures, and batch streaming without Chrome',async t=>{
 const counts=new Map();
 const server=createServer((req,res)=>{
  counts.set(req.url,(counts.get(req.url)||0)+1);
  if(req.url==='/broken')return req.socket.destroy();
  if(req.url==='/slow')return setTimeout(()=>res.writeHead(200,{'content-type':'text/html'}).end('<p>Slow</p>'),300);
  if(req.url==='/redirect')return res.writeHead(302,{location:'/page'}).end();
  if(req.url==='/missing')return res.writeHead(404,{'content-type':'text/html'}).end('<html>Missing</html>');
  if(req.url==='/gone')return res.writeHead(410,{'content-type':'text/html'}).end('Gone');
  if(req.url==='/failure')return res.writeHead(500,{'content-type':'text/html'}).end('Temporary error');
  if(req.url==='/limited')return res.writeHead(429,{'content-type':'text/html','retry-after':'60'}).end('<html>Please enable JS and disable any ad blocker</html>');
  if(req.url==='/blocked')return res.writeHead(403,{'content-type':'text/html'}).end('<html>Access denied</html>');
  if(req.url==='/challenge')return res.writeHead(200,{'content-type':'text/html'}).end('<html>Please enable JS and disable any ad blocker</html>');
  if(req.url==='/plain')return res.writeHead(200,{'content-type':'text/plain'}).end('A & B\nsecond line');
  if(req.url==='/markdown')return res.writeHead(200,{'content-type':'text/markdown'}).end('# Heading\n\nA **bold** paragraph.\n');
  res.writeHead(200,{'content-type':'text/html','x-robots-tag':'noindex','link':'</canonical>; rel="canonical"'}).end('<html><head><title>Example</title></head><body><h1>Heading</h1><p>Useful article.</p><a href="https://example.com/next">Next</a></body></html>');
 });
 const listening=once(server,'listening');server.listen(0,'127.0.0.1');await listening;
 t.after(()=>new Promise(resolve=>{server.closeAllConnections();server.close(resolve)}));
 const base='http://127.0.0.1:'+server.address().port,crawler=client();
 t.after(() => crawler.close());
 const options={useHttp:true,httpOnly:true,formats:['rawHtml','cleanHtml','markdown','text','links']};
 for(const path of ['/page','/redirect']){
  const r=await crawler.crawlUrl(base+path,options);assert.equal(r.success,true,r.error?.message);assert.equal(r.data.fetchMode,'http');assert.equal(r.data.status,200);
  assert.equal(r.data.metadata.title,'Example');assert.equal(r.data.metadata.xRobotsTag,'noindex');assert.equal(r.data.metadata.linkHeader,'</canonical>; rel="canonical"');assert.match(r.data.markdown.content,/# Heading/);assert.equal(r.data.links[0].href,'https://example.com/next');
  assert.equal(r.data.redirectedUrl,base+'/page');
 }
 for(const path of ['/broken','/slow']){const r=await crawler.crawlUrl(base+path,{...options,timeout:80,httpOnly:false});assert.equal(r.success,false);assert.equal(r.error.code,'CRAWL_ERROR');// A GET on a reused socket can reconnect once if the peer closes it.
  assert.equal(r.error.statusCode,undefined);
  assert.equal(counts.get(path),path==='/broken'?2:1);}
 for(const [path,statusCode] of [['/missing',404],['/gone',410],['/failure',500]]) {
  const result=await crawler.crawlUrl(base+path,options);
  assert.deepEqual(result,{url:base+path,success:false,data:null,
   error:{code:'CRAWL_ERROR',message:`Failed to fetch page: HTTP ${statusCode}`,statusCode}});
 }
 for(const path of ['/limited','/blocked']){
  const r=await crawler.crawlUrl(base+path,{...options,httpOnly:false});assert.equal(r.success,false);assert.equal(r.error.code,'CRAWL_BLOCKED');assert.equal(r.data.fetchMode,'http');assert.equal(counts.get(path),1);
 }
 const challenge=await crawler.crawlUrl(base+'/challenge',{...options,httpOnly:false,deferChallengeToProxy:true});assert.equal(challenge.success,false);assert.equal(challenge.data.fetchMode,'http');assert.equal(counts.get('/challenge'),1);
 const plain=await crawler.crawlUrl(base+'/plain',options);assert.equal(plain.data.text.content,'A & B\nsecond line');assert.equal(plain.data.rawHtml,undefined);
 const markdown=await crawler.crawlUrl(base+'/markdown',options);assert.equal(markdown.data.markdown.content,'# Heading\n\nA **bold** paragraph.\n');assert.equal(markdown.data.text.content,'Heading\n\nA bold paragraph.');
 for(const stream of [false,true]) {
  const result=await crawler.crawlMany([base+'/page',base+'/missing'],{...options,stream,concurrency:2});const items=stream?await Array.fromAsync(result):result;
  assert.equal(items.length,2);assert.equal(items.filter(x=>x.success).length,1);assert.equal(items.find(x=>x.success).data.fetchMode,'http');
  assert.equal(items.find(x=>!x.success).error.statusCode,404);
 }
 const defaults=await crawler.crawlUrl(base+'/page');assert.equal(defaults.data.fetchMode,'http');assert.ok(defaults.data.markdown);assert.equal(defaults.data.rawHtml,undefined);
});

test('HTTP-first requests authenticate to an explicit HTTP proxy',async t=>{
 let authenticated=0;
 const proxy=createServer((req,res)=>{
  if(req.headers['proxy-authorization']?.replace(/^basic /i,'Basic ')!=='Basic '+Buffer.from('fixture:secret').toString('base64'))return res.writeHead(407,{'proxy-authenticate':'Basic realm="fixture"'}).end();
  authenticated++;res.writeHead(200,{'content-type':'text/html'}).end('<html><body><p>Proxied HTTP</p></body></html>');
 });
 const listening=once(proxy,'listening');proxy.listen(0,'127.0.0.1');await listening;
 // Undici establishes a CONNECT tunnel even for HTTP destinations.
 proxy.on('connect',(request,socket,head)=>{
  if(request.headers['proxy-authorization']?.replace(/^basic /i,'Basic ')!=='Basic '+Buffer.from('fixture:secret').toString('base64')){socket.end('HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm="fixture"\r\n\r\n');return;}
  authenticated++;socket.write('HTTP/1.1 200 Connection Established\r\n\r\n');
  let buffered=head.toString();const respond=()=>{if(buffered.includes('\r\n\r\n')){const body='<html><body><p>Proxied HTTP</p></body></html>';socket.end(`HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: ${Buffer.byteLength(body)}\r\nConnection: close\r\n\r\n${body}`);}};
  socket.on('data',chunk=>{buffered+=chunk;respond();});respond();
 });
 const sockets=new Set();proxy.on('connection',s=>{sockets.add(s);s.on('close',()=>sockets.delete(s));});
 t.after(()=>new Promise(resolve=>{for(const s of sockets)s.destroy();proxy.close(resolve)}));
 const crawler=client();
 t.after(() => crawler.close());
 const result=await crawler.crawlUrl('http://origin.invalid/page',{useHttp:true,httpOnly:true,formats:['markdown'],proxy:{server:`http://127.0.0.1:${proxy.address().port}`,username:'fixture',password:'secret'}});
 assert.equal(result.success,true,result.error?.message);assert.equal(result.data.fetchMode,'http');assert.equal(result.data.markdown.content,'Proxied HTTP');assert.ok(authenticated>=1);
});

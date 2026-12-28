"""Exercise the actual CLI and MCP stdio process against loopback fixtures.
Run with --browser to include installed Chrome; no live websites or credentials.
"""
import argparse
import http.server
import json
import os
import pathlib
import queue
import signal
import subprocess
import tempfile
import threading
import time
import urllib.parse

parser = argparse.ArgumentParser()
parser.add_argument("--binary", default="target/debug/bulkcrawl")
parser.add_argument("--browser", action="store_true")
args = parser.parse_args()
binary = str(pathlib.Path(args.binary).resolve())
env = dict(os.environ, PROXY="")
env.pop("BULKCRAWL_BENCHMARK_PROFILE", None)
checks = []
requests = []
isolation_cookies = []
overlap = threading.Barrier(4, timeout=8)
fallback_attempts = {}
robots_status = 200


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def do_CONNECT(self):
        requests.append(("CONNECT", time.monotonic()))
        self.send_error(501)

    def do_GET(self):
        self.path = urllib.parse.urlsplit(self.path).path
        requests.append((self.path, time.monotonic()))
        first_fallback = False
        if self.path == "/fallback" or self.path.startswith("/fallback/page-"):
            fallback_attempts[self.path] = fallback_attempts.get(self.path, 0) + 1
            first_fallback = fallback_attempts[self.path] == 1
        if self.path == "/robots.txt":
            wire = b"User-agent: *\nDisallow: /blocked\nCrawl-delay: 0.05\n"
            self.send_response(robots_status)
            self.send_header("Content-Length", str(len(wire)))
            self.end_headers(); self.wfile.write(wire); return
        if self.path in ["/redirect-blocked", "/redirect-private", "/redirect-metadata"]:
            self.send_response(302)
            target = {"/redirect-blocked": "/blocked", "/redirect-private": base + "/private-target", "/redirect-metadata": "http://169.254.169.254/latest/meta-data/"}[self.path]
            self.send_header("Location", target)
            self.end_headers(); return
        if self.path == "/slow":
            time.sleep(12)
        if self.path == "/deferred-data":
            time.sleep(0.45)
            wire = b"Fresh records from the server"
            self.send_response(200)
            self.send_header("Content-Type", "text/plain")
            self.send_header("Content-Length", str(len(wire)))
            self.end_headers()
            self.wfile.write(wire)
            return
        body = "<html><head><title>Local fixture</title></head><body><h1>Local crawler fixture</h1>"
        if self.path == "/large":
            body += "<p>" + "Åäö 漢字 🦀 fixture content. " * 4000 + "</p>"
        else:
            body += "<p>" + "Useful local crawler content with complete paragraphs. " * 40 + "</p>"
        if self.path in ["/docs", "/docs/one", "/docs/two"]:
            body += '<a href="/docs/one">One</a><a href="/docs/two">Two</a><a href="/outside">Outside</a>'
        if self.path == "/handbook":
            body = """<html><head><link rel="canonical" href="https://archive.invalid/guide/"></head>
              <body><main><h1>Handbook</h1><a href="#intro">Introduction</a></main>
              <nav><a href="/handbook/start">Browse chapters</a></nav>"""
        if self.path == "/handbook/start":
            body = """<html><head><base href="./section/"><link rel="canonical" href="/index"></head>
              <body><main><h1>Chapter</h1><a href="notes">Notes</a></main>"""
        if self.path == "/fallback":
            body += '<a href="/fallback/page-1">One</a><a href="/fallback/page-2">Two</a>'
        if self.path == "/headers":
            body += "<p>Language: " + self.headers.get("Accept-Language", "missing") + "</p>"
        if self.path == "/timed-redirect":
            body += '<script>setTimeout(() => location.replace("/browser"), 160)</script>'
        if self.path == "/automatic-shell":
            body = """<html><body><main></main><script>
              const root = document.querySelector('main');
              setTimeout(() => {
                root.textContent = 'Available entries: 0';
                setTimeout(() => {
                  root.innerHTML = '<h1>Directory</h1><p>Available entries: 28</p>';
                }, 260);
              }, 410);
            </script>"""
        if self.path == "/automatic-chain":
            # Keep enough initial text that a length heuristic alone would return early.
            body += """<article></article><script>
              fetch('/deferred-data').then(r => r.text()).then(first => {
                const xhr = new XMLHttpRequest();
                xhr.open('GET', '/deferred-data?second');
                xhr.onload = () => requestAnimationFrame(() => requestAnimationFrame(() => {
                  document.querySelector('article').textContent = xhr.responseText + ' on the second frame';
                }));
                xhr.send();
              });
            </script>"""
        if self.path == "/automatic-poll":
            body += """<main>Current page is readable</main><script>
              fetch('/slow');
              setInterval(() => document.body.dataset.tick = performance.now(), 15);
            </script>"""
        if self.path == "/automatic-live":
            # A persistent request and decorative DOM mutations should not
            # keep an already rendered article open for the entire budget.
            body += """<div aria-hidden="true"></div><script>
              fetch('/slow');
              const decoration = document.querySelector('div');
              setInterval(() => decoration.replaceChildren(document.createElement('i')), 25);
            </script>"""
        if self.path == "/automatic-busy":
            body += """<main aria-busy="true"><article></article></main><script>
              fetch('/slow');
              const main = document.querySelector('main');
              main.firstChild.textContent = 'Previous data from the catalog. '.repeat(30);
              setTimeout(() => {
                main.firstChild.textContent = 'The refreshed catalog is available.';
                main.setAttribute('aria-busy', 'false');
              }, 2250);
            </script>"""
        if self.path == "/late-selector":
            body += """<main></main><script>
                const panel = document.querySelector("main");
                setTimeout(() => {
                    panel.innerHTML = '<h2>Inventory</h2><section aria-busy="true">Loading</section>';
                    setTimeout(() => panel.querySelector("section").outerHTML =
                        "<p>Delayed records arrived</p>", 160);
                }, 1200);
                </script>"""
        if self.path == "/selector-replaced":
            body += """<style>
                @keyframes reveal { to {height:28px} }
                #target {height:0; overflow:hidden}
                .incoming {animation:reveal 150ms steps(1,end) forwards}
                </style><div id="target">Stale target</div>
                <iframe src="/missing"></iframe>
                <script>setTimeout(() => {
                    document.querySelector('#target').outerHTML =
                        '<div id="target" class="incoming">New target</div>';
                }, 70)</script>"""
        if self.path in ["/grid-mount", "/panels-mount", "/skeleton-mount", "/spinner-mount"]:
            initial = {
                "/grid-mount": '<div role="grid" aria-colcount="3"><div role="gridcell" aria-colindex="1">Item</div></div>',
                "/panels-mount": '<div role="tabpanel"></div><div role="tabpanel"></div>',
                "/skeleton-mount": '<div class="card__skeleton"></div><div class="row-skeleton"></div>',
                "/spinner-mount": '<div class="spinner" aria-label="Updating"></div>',
            }[self.path]
            body += f'''<main><h2>Inventory</h2><section>{initial}</section></main>
                <script>setTimeout(() => document.querySelector("section").textContent = "Available stock", 125);</script>'''
        if self.path in ["/table-mount", "/responsive-table", "/tables-ready"]:
            head = '<thead><tr><th>Product</th></tr></thead>'
            row = '<tr><td>Available</td></tr>'
            body += f'<main><table>{head}<tbody>{row}<!----></tbody></table>'
            if self.path != "/tables-ready":
                if self.path == "/responsive-table":
                    body += '<style>thead { display:none }</style>'
                body += f'<table>{head}<tbody id="orders"> <!--rows--> </tbody></table></main>'
                body += """<script>setTimeout(() => document.getElementById("orders").innerHTML =
                    "<tr><td>Backordered</td></tr>", 125)</script>"""
            else:
                body += f'<table hidden>{head}<tbody><!----></tbody></table><table>{head}<tbody></tbody></table></main>'
                body += '<script>setTimeout(() => document.querySelector("main").textContent="Captured too late", 190)</script>'
        if self.path in ["/active-panel", "/loading-group", "/icon-and-inactive"]:
            tab = '<button role="tab" id="tab" aria-controls="stock" aria-selected="true">Details</button>'
            panel = '<section role="tabpanel" aria-labelledby="tab" id="stock"></section>'
            icon = '<a href="/"><span>Details <span role="img" class="is-loading" aria-label="Updating"></span></span></a>'
            initial = {
                "/active-panel": tab + panel,
                "/loading-group": '<div class="tile--skeleton tile--loading"><i></i></div>' * 2,
                "/icon-and-inactive": icon + tab.replace("true", "false") + panel,
            }[self.path]
            body += f'<main><h2>Inventory</h2>{initial}</main>'
            if self.path == "/icon-and-inactive":
                body += '<script>setTimeout(() => document.querySelector("main").textContent="Captured too late", 190)</script>'
            else:
                body += '<script>setTimeout(() => document.querySelector("main").textContent="Inventory complete", 390)</script>'
        if self.path == "/busy-churn":
            body += """<main aria-busy="true"><h2>Inventory</h2><section>Pending</section></main>
                <script>
                const panel = document.querySelector("main");
                const ticker = setInterval(() => panel.querySelector("section").textContent = Date.now(), 3);
                setTimeout(() => {
                    clearInterval(ticker);
                    panel.querySelector("section").textContent = "Inventory complete";
                    panel.setAttribute("aria-busy","false");
                }, 300);
                setTimeout(() => panel.textContent = "Captured too late", 1100);
                </script>"""
        if self.path == "/css-finish":
            body += """<style>@keyframes finish { to {opacity:0} }
                progress { animation:finish 300ms steps(1,end) forwards }</style>
                <main><h2>Inventory</h2><progress></progress></main>
                <script>setTimeout(() => document.querySelector("main").textContent="Captured too late", 1100);</script>"""
        if self.path == "/cards-pending":
            body += '<main><h2>Catalogue</h2>'
            body += '<section><div style="min-height: 32px"><!----></div><div></div></section>' * 3
            body += """</main><script>
                const cards = document.querySelectorAll("main section");
                setTimeout(() => {
                    cards.forEach((card, i) => card.lastElementChild.textContent = "Product " + i);
                    cards[0].lastElementChild.innerHTML += "<progress></progress>";
                }, 420);
                setTimeout(() => cards[0].lastElementChild.innerHTML = "<table><tr><td>Stock available</td></tr></table>", 820);
                </script>"""
        if self.path == "/busy-handoff":
            body += """<main><h2>Tickets</h2><section aria-busy="true">Pending</section></main>
                <script>
                const row = document.querySelector("section");
                setTimeout(() => {
                    row.setAttribute("aria-busy","false");
                    row.innerHTML = "<progress></progress>";
                }, 140);
                setTimeout(() => row.textContent = "Tickets available", 420);
                </script>"""
        if self.path == "/code-pending":
            body += """<main><h2>Guide</h2><pre><code></code></pre><pre><code></code></pre>
                <pre aria-hidden="true"><code></code></pre></main><script>
                const blocks = document.querySelectorAll("pre > code");
                setTimeout(() => blocks[0].textContent = 'firstExample()', 420);
                setTimeout(() => blocks[1].textContent = 'secondExample()', 750);
                </script>"""
        if self.path in ["/loading", "/busy", "/ready", "/stuck"]:
            indicator = {
                "/loading": '<span role="progressbar">Pending</span>',
                "/busy": '<div aria-busy="true">Pending</div>',
                "/ready": '<progress value="1" max="3"></progress><span role="progressbar" hidden>Hidden</span><div aria-busy="true" style="display:none">Hidden</div><div role="progressbar" style="height:0"></div><pre><code></code></pre><pre><code>complete()</code></pre>',
                "/stuck": '<progress></progress>',
            }[self.path]
            body += f'<header aria-busy="true">Ticker</header><main><h2>Records</h2>{indicator}</main>'
            if self.path != "/stuck":
                delay = 1100 if self.path == "/ready" else 450
                body += f'''<script>setTimeout(() => {{
                    document.querySelector("main").innerHTML = "<h2>Records</h2><p>Results arrived</p>";
                }}, {delay});</script>'''
        if self.path in ["/refresh", "/replacement", "/busy-replacement"]:
            replacement = {
                "/refresh": '<p>Complete list of products available today</p><progress></progress>',
                "/replacement": '<progress></progress>',
                "/busy-replacement": '<div aria-busy="true">Long placeholder while fetching additional results</div>',
            }[self.path]
            body += f'''<main><h2>Records</h2><section><progress></progress><progress></progress></section></main>
                <script>
                const region = document.querySelector("section");
                setTimeout(() => region.innerHTML = '{replacement}', 350);
                setTimeout(() => region.textContent = 'Final update', 1050);
                </script>'''
        if self.path == "/guard":
            body += f'''<p id="guard">pending</p><script>
            Promise.allSettled([
              fetch('{base}/private-target', {{mode:'no-cors'}}),
              fetch('/redirect-private', {{mode:'no-cors'}}),
              fetch('/redirect-metadata', {{mode:'no-cors'}})
            ]).then(() => document.querySelector('#guard').textContent='guard checks finished');
            </script>'''
        if self.path in ["/browser", "/browser-next"]:
            body += '''<input id="name" aria-label="Name"><button id="save" onclick="localStorage.setItem('saved',document.querySelector('#name').value);document.querySelector('#status').textContent='Saved '+localStorage.getItem('saved')">Save</button>
            <p id="status"></p><p id="locale"></p><script>document.querySelector('#status').textContent='Stored '+(localStorage.getItem('saved')||'empty'); document.querySelector('#locale').textContent=navigator.languages.join(',')+' '+Intl.DateTimeFormat().resolvedOptions().timeZone;</script>'''
        if self.path.startswith("/overlap/"):
            index = int(self.path.rsplit("/", 1)[1])
            try:
                overlap.wait()
            except threading.BrokenBarrierError:
                self.send_error(503, "Browser requests did not overlap")
                return
            body += f"""<main></main><script>
                const previous = localStorage.getItem('job') || document.cookie || 'clean';
                localStorage.job = '{index}'; document.cookie = 'job={index}; path=/';
                setTimeout(()=>document.querySelector('main').innerHTML =
                    '<h2>' + previous + ' job ' + localStorage.job + '</h2>', {220-index*50});
            </script>"""
        if self.path == "/late-results":
            body += """<main></main><script>setTimeout(() => {
                const main = document.querySelector('main');
                main.innerHTML = '<h2>Results</h2><p>0 entries</p>';
                queueMicrotask(() => requestAnimationFrame(() => {
                    main.lastChild.textContent = '47 available entries';
                    main.insertAdjacentHTML('beforeend', '<pre><code>show entries</code></pre>');
                }));
            }, 120)</script>"""
        if self.path == "/delayed-options":
            body += """<main><h2>Inventory</h2>
             <fieldset><legend>Shipping</legend><!----></fieldset>
             <fieldset><legend>Origin</legend><label><input type="checkbox">Domestic</label></fieldset>
             <script>setTimeout(()=>document.querySelector('fieldset').insertAdjacentHTML(
             'beforeend','<label><input type="checkbox">International shipping choice</label>'),120)</script></main>"""
        if self.path in ["/prompt", "/handoff", "/embedded"]:
            body = """<html><body><p>Human verification required</p>
                <textarea style="display:none">Widget state</textarea>
                <a href="/verification">Click to continue</a>"""
            if self.path == "/handoff":
                body += """<script>setTimeout(() => {
                    document.body.innerHTML='<main><h2>Automatic handoff complete</h2></main>';
                }, 9000)</script>"""
            if self.path == "/embedded":
                body += """<textarea>Normal content</textarea>
                <script>setTimeout(() => {
                    document.body.innerHTML='<main><h2>Late content ready</h2></main>';
                }, 10600)</script>"""
        if self.path.startswith("/isolation"):
            isolation_cookies.append(self.headers.get("Cookie", ""))
            if self.path == "/isolation":
                body += ''.join(f'<a href="/isolation/one/{i}">First {i}</a>' for i in range(4))
            elif self.path.startswith("/isolation/one/"):
                body += f'<a href="/isolation/two/{self.path.rsplit("/", 1)[1]}">Next level</a>'
            body += '''<p id="isolation-state"></p><script>(async()=>{
              const dirty=document.cookie || localStorage.length || sessionStorage.length || window.name || window.isolationMarker ||
                (await indexedDB.databases()).length || (await caches.keys()).length;
              document.querySelector('#isolation-state').textContent=dirty?'STATEDIRTY':'STATECLEAN';
              document.cookie='sentinel=one; path=/';localStorage.sentinel='one';sessionStorage.sentinel='one';window.name='one';window.isolationMarker=true;
              await new Promise((resolve,reject)=>{const r=indexedDB.open('sentinel',1);r.onupgradeneeded=()=>r.result.createObjectStore('data');r.onsuccess=()=>{r.result.close();resolve()};r.onerror=()=>reject(r.error)});
              await (await caches.open('sentinel')).put('/cached',new Response('one'));
              addEventListener('pagehide',()=>{localStorage.sentinel='late';sessionStorage.sentinel='late';document.cookie='late=one; path=/'});
              document.body.dataset.ready='yes';
            })()</script>'''
            if self.path == "/isolation/single":
                body += """<p id="focus-state">FOCUSCLEAN</p><script>
                  function changed(){document.getElementById('focus-state').textContent='FOCUSDIRTY'}
                  document.addEventListener('visibilitychange', changed)
                  window.addEventListener('blur', changed)
                  // Window activation can lag initial script execution on macOS.
                  // A background target must never hide or blur the active page.
                  if(document.hidden) changed()
                </script>"""
        body += "</body></html>"
        wire = body.encode()
        self.send_response(403 if first_fallback else 404 if self.path == "/missing" else 200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(wire)))
        self.end_headers()
        try:
            self.wfile.write(wire)
        except (BrokenPipeError, ConnectionResetError):
            pass


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
threading.Thread(target=server.serve_forever, daemon=True).start()
base = f"http://127.0.0.1:{server.server_port}"
fixture_config = tempfile.TemporaryDirectory()
proxy_config = pathlib.Path(fixture_config.name) / "fixture.json"
proxy_config.write_text(json.dumps({"proxy": {"server": base}}))
crawl_base = base


def cli(*command):
    return subprocess.run([binary, *command], env=env, text=True, capture_output=True, timeout=30)


def descendants(parent):
    if os.name == "nt":
        return set()
    rows = subprocess.check_output(["ps", "-axo", "pid=,ppid="], text=True)
    pairs = [tuple(map(int, row.split())) for row in rows.splitlines()]
    found = {parent}
    while True:
        added = {pid for pid, ppid in pairs if ppid in found} - found
        if not added:
            return found - {parent}
        found.update(added)


def assert_stopped(pids):
    deadline = time.monotonic() + 8
    while pids and time.monotonic() < deadline:
        for pid in list(pids):
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                pids.remove(pid)
        if pids:
            time.sleep(0.1)
    assert not pids, "Browser child processes survived cleanup"


class MCP:
    def __init__(self, public_only=False, direct=False):
        self.proc = subprocess.Popen([binary, *([] if direct else ["--config", str(proxy_config)]), *(["--public-only"] if public_only else []), "mcp"], env=env, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, bufsize=1)
        self.messages = queue.Queue()
        self.stderr = []
        self.ids = 0
        self.pending = {}
        threading.Thread(target=self.read, daemon=True).start()
        threading.Thread(target=lambda: self.stderr.extend(self.proc.stderr), daemon=True).start()
        init = self.call("initialize", {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "fixture", "version": "1"}})
        assert init["result"]["capabilities"]["tools"] == {}
        self.send({"method": "notifications/initialized"})

    def read(self):
        try:
            for line in self.proc.stdout:
                self.messages.put(json.loads(line))
        except Exception as error:
            self.messages.put(error)

    def send(self, message):
        self.proc.stdin.write(json.dumps(dict(jsonrpc="2.0", **message)) + "\n")
        self.proc.stdin.flush()

    def request(self, method, params=None):
        self.ids += 1
        self.send(dict(id=self.ids, method=method, **({"params": params} if params is not None else {})))
        return self.ids

    def wait(self, request_id):
        deadline = time.monotonic() + 40
        while request_id not in self.pending:
            message = self.messages.get(timeout=max(0.01, deadline - time.monotonic()))
            if isinstance(message, Exception):
                raise message
            if "id" in message:
                self.pending[message["id"]] = message
        return self.pending.pop(request_id)

    def call(self, method, params=None):
        return self.wait(self.request(method, params))

    def tool(self, name, arguments):
        response = self.call("tools/call", {"name": name, "arguments": arguments})
        assert "result" in response, response
        return response["result"]

    def data(self, name, arguments):
        result = self.tool(name, arguments)
        assert not result.get("isError"), result
        return result["structuredContent"]

    def close(self):
        children = descendants(self.proc.pid)
        self.proc.stdin.close()
        assert self.proc.wait(timeout=12) == 0, "".join(self.stderr)
        assert_stopped(children)


try:
    assert cli("--version").returncode == 0
    assert "mcp" in cli("--help").stdout
    assert cli("scrape", base, "--unknown").returncode == 2
    assert cli("scrape", "file:///tmp/nope").returncode == 1
    checks.append("CLI help, version and invalid arguments")

    result = cli("scrape", base, "--browser", "never", "--formats", "markdown")
    assert result.returncode == 0, result
    assert "Local crawler fixture" in json.loads(result.stdout)["data"]["markdown"]["content"]
    with tempfile.TemporaryDirectory() as temp:
        output = pathlib.Path(temp) / "page.md"
        result = cli("scrape", base, "--browser", "never", "--markdown", "--output", str(output))
        assert result.returncode == 0 and not result.stdout, result.stderr
        assert "# Local crawler fixture" in output.read_text()
        config = pathlib.Path(temp) / "config.yaml"
        config.write_text("webCrawler:\n  httpOnly: true\nlocation:\n  languages: [en-US, en]\n  timezone: Europe/Stockholm\n")
        result = cli("--config", str(config), "scrape", base + "/headers", "--languages", "sv-SE,sv", "--markdown")
        assert result.returncode == 0 and "sv-SE,sv;q=0.9" in result.stdout, result
    checks.append("HTTP scrape, Markdown file and config/language override")

    result = cli("--config", str(proxy_config), "crawl", crawl_base + "/docs", "--browser", "never", "--max-pages", "3", "--max-depth", "2")
    assert result.returncode == 0, result
    pages = json.loads(result.stdout)["pages"]
    assert len(pages) == 3 and all("/docs" in page["url"] for page in pages), pages
    result = cli("scrape", base + "/missing", "--browser", "never")
    assert result.returncode == 1 and not json.loads(result.stdout)["success"]
    assert cli("map", base, "--limit", "0").returncode == 1
    checks.append("Bounded crawl scope, failed crawl exit code and map validation")

    for mode in (["never", "always"] if args.browser else ["never"]):
        root = base + "/handbook"
        result = cli("crawl", root, "--browser", mode, "--stealth=false",
                     "--formats", "markdown", "--max-depth", "2", "--max-pages", "4")
        assert result.returncode == 0, result
        pages = json.loads(result.stdout)["pages"]
        assert [p["url"] for p in pages] == [root, root + "/start", root + "/section/notes"], pages
        seed, chapter = (p["data"] for p in pages[:2])
        assert seed["metadata"]["canonical"] == "https://archive.invalid/guide/"
        assert [link["href"] for link in seed["links"]] == [root + "#intro", root + "/start"]
        assert "Browse chapters" not in seed["markdown"]["content"]
        assert root + "/section/notes" in chapter["markdown"]["content"]
    checks.append("Deep crawls discover navigation before cleaning and honor the document base across levels")

    before = len(requests)
    result = cli("scrape", base, "--browser", "never", "--pacing-min-ms", "401", "--pacing-max-ms", "100")
    assert result.returncode == 1 and "pacingMinMs" in result.stderr, result
    assert len(requests) == before
    # Adaptive pacing starts at worker admission, before robots.txt and the
    # first connection. Measuring from the first HTTP arrival subtracts that
    # setup time. Use a fixed interval above the default maximum and check
    # the earliest possible child request against the start of this crawl.
    started = time.monotonic()
    result = cli("crawl", crawl_base + "/docs", "--browser", "never", "--max-pages", "3",
                 "--pacing-min-ms", "800", "--pacing-max-ms", "800")
    assert result.returncode == 0, result
    times = [stamp for path, stamp in requests[before:] if path.startswith("/docs")]
    assert len(times) == 3 and times[1] - started >= 0.8, (started, times)

    for url in ["http://169.254.169.254/", "http://2852039166/", "http://[::ffff:169.254.169.254]/"]:
        assert cli("scrape", url, "--browser", "never").returncode == 1
    before = len(requests)
    assert cli("--public-only", "scrape", base, "--browser", "never").returncode == 1
    assert len(requests) == before
    for path in ["/blocked", "/redirect-blocked"]:
        result = cli("scrape", base + path, "--browser", "never", "--respect-robots-txt")
        assert result.returncode == 1 and "robots.txt" in result.stdout, result
    assert not any(path == "/blocked" for path, _ in requests)
    for status, expected_code in [(404, 0), (503, 1), (429, 1)]:
        robots_status = status
        result = cli("scrape", base + "/allowed", "--browser", "never", "--respect-robots-txt")
        assert result.returncode == expected_code, (status, result)
    robots_status = 200
    before = sum(path == "/robots.txt" for path, _ in requests)
    result = cli("--config", str(proxy_config), "crawl", crawl_base + "/docs", "--browser", "never", "--max-pages", "3", "--crawl-delay-ms", "200", "--pacing-min-ms", "0", "--pacing-max-ms", "0")
    assert result.returncode == 0, result
    assert sum(path == "/robots.txt" for path, _ in requests) - before == 1
    times = [stamp for path, stamp in requests if path.startswith("/docs")][-3:]
    assert all(b - a >= 0.18 for a, b in zip(times, times[1:])), times
    assert cli("scrape", base + "/redirect-metadata", "--browser", "never").returncode == 1
    public = MCP(public_only=True)
    try:
        result = public.tool("scrape", {"url": base, "options": {"browser": "never"}})
        assert result.get("isError"), result
    finally:
        public.close()
    checks.append("Robots denial, redirects, per-origin cache/pacing, metadata and public-only CLI/MCP")

    mcp = MCP()
    try:
        tool_list = mcp.call("tools/list")["result"]["tools"]
        assert {tool["name"] for tool in tool_list} == {"scrape", "crawl", "map", "result_read", "browser_open", "browser_observe", "browser_action", "browser_close"}
        assert "error" in mcp.call("tools/call", {"name": "missing", "arguments": {}})
        assert mcp.data("scrape", {"url": base, "options": {"browser": "never"}})["success"]
        assert mcp.data("scrape", {"url": base, "options": {"browser": "never", "pacingMinMs": 0, "pacingMaxMs": 0}})["success"]
        before = len(requests)
        assert mcp.tool("scrape", {"url": base, "options": {"pacingMinMs": 401, "pacingMaxMs": 100}})["isError"]
        assert len(requests) == before
        assert mcp.tool("scrape", {"url": "file:///tmp/nope"})["isError"]
        assert mcp.tool("map", {"url": base, "limit": 0})["isError"]
        pages = mcp.data("crawl", {"url": crawl_base + "/docs", "maxPages": 2, "options": {"browser": "never", "formats": ["text"]}})
        # Deep traversal also adds Markdown and links; retrieve if it exceeds the inline budget.
        if not pages.get("truncated"):
            assert len(pages["pages"]) == 2
        checks.append("MCP handshake, tool schemas, scrape/crawl and tool errors")

        result = mcp.data("scrape", {"url": base + "/large", "options": {"browser": "never", "formats": ["markdown"]}})
        assert result["truncated"]
        content = result["content"]
        offset = result["nextOffset"]
        while offset is not None:
            part = mcp.data("result_read", {"resultId": result["resultId"], "offset": offset})
            content += part["content"]
            offset = part["nextOffset"]
        assert len(content.encode()) == result["totalBytes"]
        assert json.loads(content)["data"]["markdown"]["content"].count("🦀") == 4000
        checks.append("Large MCP result retrieval preserves UTF-8 content")

        pending = mcp.request("tools/call", {"name": "scrape", "arguments": {"url": base + "/slow", "options": {"browser": "never"}}})
        time.sleep(0.2)
        start = time.monotonic()
        mcp.send({"method": "notifications/cancelled", "params": {"requestId": pending, "reason": "Fixture cancellation"}})
        assert mcp.data("scrape", {"url": base, "options": {"browser": "never"}})["success"]
        assert time.monotonic() - start < 5
        checks.append("MCP cancellation releases crawler for the next request")

        if args.browser:
            concurrent = MCP(direct=True)
            try:
                options = {"browser": "always", "stealth": False, "waitForSelector": "main h2", "timeout": 15000}
                calls = [concurrent.request("tools/call", {"name":"scrape","arguments":{
                    "url":base + f"/overlap/{i}","options":options}}) for i in range(4)]
                for i, rid in enumerate(calls):
                    result = concurrent.wait(rid)["result"]
                    assert not result.get("isError"), result
                    md = result["structuredContent"]["data"]["markdown"]["content"]
                    assert f"clean job {i}" in md, md
                blocked = concurrent.request("tools/call", {"name":"scrape","arguments":{
                    "url":base + "/browser","options":dict(options, waitForSelector="#not-ready")}})
                sibling = concurrent.data("scrape", {"url":base + "/late-results", "options":options})
                assert "47 available entries" in sibling["data"]["markdown"]["content"]
                assert blocked not in concurrent.pending, "Slow request delayed its sibling"
                concurrent.send({"method":"notifications/cancelled","params":{"requestId":blocked}})
                assert concurrent.data("scrape", {"url":base + "/late-results", "options":options})["success"]
                automatic = dict(browser="always", stealth=False, timeout=6000, formats=["markdown"])
                for path, expected in [
                    ("/automatic-shell", "Available entries: 28"),
                    ("/automatic-chain", "Fresh records from the server on the second frame"),
                    ("/automatic-poll", "Current page is readable"),
                    ("/automatic-busy", "The refreshed catalog is available."),
                ]:
                    result = concurrent.data("scrape", {"url":base + path, "options":automatic})
                    md = result["data"]["markdown"]["content"]
                    assert expected in md, (path, md)
                checks.append("Automatic browser reads wait for delayed mounts and chained requests but bound long polls")
                started = time.monotonic()
                live = concurrent.data("scrape", {"url":base + "/automatic-live",
                                                  "options":dict(automatic, timeout=24000)})
                assert "Useful local crawler content" in live["data"]["markdown"]["content"]
                assert time.monotonic() - started < 5, "Stable content waited for a background poll"
                checks.append("Stable reading text settles despite background requests and decorative DOM churn")
            finally:
                concurrent.close()
            checks.append("Four simultaneous MCP scrapes render independently and keep their request IDs")

            for path in ["/blocked", "/redirect-blocked"]:
                result = cli("scrape", base + path, "--browser", "always", "--stealth=false", "--respect-robots-txt", "--timeout", "10000")
                assert result.returncode == 1, result
            assert not any(path == "/blocked" for path, _ in requests)
            redirected = cli("scrape", base + "/timed-redirect", "--browser", "always",
                             "--stealth=false", "--timeout", "8000", "--wait-for-selector", "#status")
            assert redirected.returncode == 0, redirected
            assert "Stored empty" in json.loads(redirected.stdout)["data"]["markdown"]["content"]
            result = cli("scrape", base + "/selector-replaced", "--browser", "always",
                         "--stealth=false", "--timeout", "8000", "--wait-for-selector", "#target")
            assert result.returncode == 0, result
            data = json.loads(result.stdout)["data"]
            assert data["status"] == 200 and "New target" in data["markdown"]["content"], data
            assert "Stale target" not in data["markdown"]["content"], data
            checks.append("Selector follows a replacement through a CSS resize and ignores iframe status")
            checks.append("Selector wait resumes after a script navigates to another document")
            result = cli("scrape", base + "/late-selector", "--browser", "always",
                         "--stealth=false", "--timeout", "8000", "--wait-for-selector", "main h2")
            assert result.returncode == 0, result
            assert "Delayed records arrived" in json.loads(result.stdout)["data"]["markdown"]["content"]
            checks.append("Selector retries still wait for busy content after the first observation expires")
            for path in ["/loading", "/busy", "/ready", "/stuck"]:
                result = cli("scrape", base + path, "--browser", "always",
                             "--stealth=false", "--timeout", "8000", "--wait-for-selector", "main h2")
                assert result.returncode == 0, (path, result)
                md = json.loads(result.stdout)["data"]["markdown"]["content"]
                assert "Records" in md and ("Results arrived" in md) == (path in ["/loading", "/busy"]), (path, md)
            checks.append("Browser waits for active result regions, skips hidden and determinate indicators and bounds stuck waits")
            result = cli("scrape", base + "/code-pending", "--browser", "always",
                         "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
            assert result.returncode == 0, result
            md = json.loads(result.stdout)["data"]["markdown"]["content"]
            assert "firstExample()" in md and "secondExample()" in md, md
            checks.append("Browser waits for grouped empty code blocks to fill progressively")
            result = cli("scrape", base + "/busy-handoff", "--browser", "always",
                         "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main")
            assert result.returncode == 0, result
            assert "Tickets available" in json.loads(result.stdout)["data"]["markdown"]["content"]
            checks.append("Capture follows an original busy region through its replacement loader")
            result = cli("scrape", base + "/cards-pending", "--browser", "always",
                         "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
            assert result.returncode == 0, result
            md = json.loads(result.stdout)["data"]["markdown"]["content"]
            assert "Stock available" in md and "Product 2" in md, md
            checks.append("Browser waits for empty cards to mount and finish loading their first results")
            for path in ["/grid-mount", "/panels-mount", "/skeleton-mount", "/spinner-mount"]:
                result = cli("scrape", base + path, "--browser", "always",
                             "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
                assert result.returncode == 0, result
                assert "Available stock" in json.loads(result.stdout)["data"]["markdown"]["content"], path
            checks.append("Without a fixed delay, partial grids and pending components have time to finish rendering")
            for path in ["/table-mount", "/responsive-table", "/tables-ready"]:
                result = cli("scrape", base + path, "--browser", "always",
                             "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main td")
                assert result.returncode == 0, (path, result)
                md = json.loads(result.stdout)["data"]["markdown"]["content"]
                assert "Available" in md and "Captured too late" not in md, (path, md)
                if path != "/tables-ready":
                    assert "Backordered" in md, md
            checks.append("Tables load independently without delaying filled, hidden or ordinary empty tables")
            for path in ["/active-panel", "/loading-group", "/icon-and-inactive"]:
                result = cli("scrape", base + path, "--browser", "always",
                             "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
                assert result.returncode == 0, (path, result)
                md = json.loads(result.stdout)["data"]["markdown"]["content"]
                expected = "Details" if path == "/icon-and-inactive" else "Inventory complete"
                assert expected in md and "Captured too late" not in md, (path, md)
            checks.append("Selected tabs and groups of loading skeletons get more time than inactive panels and inline icons")
            for path, expected in [("/busy-churn", "Inventory complete"), ("/css-finish", "Inventory")]:
                result = cli("scrape", base + path, "--browser", "always",
                             "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
                assert result.returncode == 0, (path, result)
                md = json.loads(result.stdout)["data"]["markdown"]["content"]
                assert expected in md and "Captured too late" not in md, (path, md)
            checks.append("Busy-state changes under continuous updates and CSS-only completion both release the wait")
            for path in ["/refresh", "/replacement", "/busy-replacement"]:
                result = cli("scrape", base + path, "--browser", "always",
                             "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
                assert result.returncode == 0, (path, result)
                md = json.loads(result.stdout)["data"]["markdown"]["content"]
                expected = "Complete list of products" if path == "/refresh" else "Final update"
                assert expected in md, (path, md)
            checks.append("Separate refreshes finish early only after readable content arrives and explicit busy states end")
            deep_browser = cli("crawl", base + "/docs", "--browser", "always", "--stealth=false", "--max-pages", "3", "--timeout", "15000")
            assert deep_browser.returncode == 0 and len(json.loads(deep_browser.stdout)["pages"]) == 3, deep_browser

            late = cli("scrape", base + "/late-results", "--browser", "always",
                       "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
            assert late.returncode == 0 and "47 available entries" in late.stdout and "show entries" in late.stdout, late
            checks.append("Capture includes data rendered immediately after the selector appears")

            choices = cli("scrape", base + "/delayed-options", "--browser", "always",
                          "--stealth=false", "--timeout", "5000", "--wait-for-selector", "main h2")
            assert choices.returncode == 0 and "International shipping choice" in choices.stdout, choices
            checks.append("Capture follows delayed choice groups after the main results are visible")

            for path, expected in [("/handoff", "Automatic handoff complete"), ("/embedded", "Late content ready")]:
                result = cli("scrape", base + path, "--browser", "always", "--stealth=false",
                             "--timeout", "16000", "--wait-for-selector", "main h2")
                assert result.returncode == 0 and expected in result.stdout, result
            result = cli("scrape", base + "/prompt", "--browser", "always", "--stealth=false",
                         "--timeout", "16000", "--wait-for-selector", "main h2")
            assert result.returncode != 0 and "Browser verification blocked" in result.stdout + result.stderr, result
            assert not any(path == "/verification" for path, _ in requests)
            checks.append("Stalled manual verification is a failure, automatic handoffs and embedded widgets keep waiting")

            isolated = cli("crawl", base + "/isolation", "--browser", "always", "--stealth=false",
                           "--max-pages", "9", "--max-depth", "2", "--timeout", "15000",
                           "--wait-for-selector", 'body[data-ready="yes"]')
            assert isolated.returncode == 0, isolated
            isolated_pages = json.loads(isolated.stdout)["pages"]
            assert len(isolated_pages) == 9, isolated_pages
            for page in isolated_pages:
                markdown = page["data"]["markdown"]["content"]
                assert page["success"] and "STATECLEAN" in markdown and "STATEDIRTY" not in markdown, page
            assert len(isolation_cookies) == 9 and not any(isolation_cookies), isolation_cookies
            assert not any(path.startswith("/.bulkcrawl-reset-") for path, _ in requests)
            checks.append("Guarded deep crawl reuses clean contexts across three levels without leaking storage or cookies")

            direct = MCP(direct=True)
            try:
                opts = dict(browser="always", stealth=False, timeout=15000, waitAfterLoad=150,
                            waitForSelector='body[data-ready="yes"]', formats=["markdown"])
                for _ in range(5):
                    page = direct.data("scrape", {"url": base + "/isolation/single", "options": opts})
                    text = page["data"]["markdown"]["content"]
                    assert page["success"] and "STATECLEAN" in text and "STATEDIRTY" not in text, page
                    assert "FOCUSCLEAN" in text and "FOCUSDIRTY" not in text, page
                assert len(isolation_cookies) == 14 and not any(isolation_cookies), isolation_cookies
            finally:
                direct.close()
            checks.append("Repeated guarded scrapes preserve focus and isolate state across fresh tabs")

            fallback = cli("crawl", base + "/fallback", "--browser", "always",
                           "--max-pages", "3", "--max-depth", "1", "--timeout", "15000")
            assert fallback.returncode == 0, fallback
            fallback_pages = json.loads(fallback.stdout)["pages"]
            assert len(fallback_pages) == 3 and all(page["success"] for page in fallback_pages), fallback_pages
            assert fallback_attempts == {"/fallback": 2, "/fallback/page-1": 2, "/fallback/page-2": 2}, fallback_attempts
            checks.append("Guarded stealth fallbacks do not reuse contexts tied to expired per-attempt relays")

            guarded = MCP(public_only=True)
            try:
                # The local fixture acts as a trusted upstream proxy. No request
                # is sent to this public IP; its literal address avoids external DNS.
                guard_result = guarded.tool("browser_open", {"url": "http://93.184.216.34:8080/guard", "options": {"timeout": 15000, "waitAfterLoad": 1000}})
                assert not guard_result.get("isError"), (guard_result, requests[-15:])
                opened_guard = guard_result["structuredContent"]
                guard_id = opened_guard["sessionId"]
                assert "guard checks finished" in opened_guard["snapshot"]["text"], opened_guard
                assert not any(path == "/private-target" for path, _ in requests)
                assert guarded.tool("browser_action", {"sessionId": guard_id, "action": {"type": "navigate", "url": base}}).get("isError")
            finally:
                guarded.close()
            checks.append("Chrome robots redirects, guarded subresources and operator-enforced MCP network policy")
            opened = mcp.data("browser_open", {"url": base + "/browser", "options": {"timeout": 10000, "languages": ["sv-SE", "sv"], "timezone": "Europe/Stockholm"}})
            session = opened["sessionId"]
            assert "Stored empty" in opened["snapshot"]["text"]
            assert "sv-SE,sv Europe/Stockholm" in opened["snapshot"]["text"]
            assert any(item["selector"] == "#name" for item in opened["snapshot"]["elements"])
            def act(action):
                return mcp.data("browser_action", {"sessionId": session, "action": action})
            act({"type": "fill", "selector": "#name", "text": "Rust agent"})
            act({"type": "press", "key": "Tab"})
            saved = act({"type": "click", "selector": "#save"})
            assert "Saved Rust agent" in saved["snapshot"]["text"]
            act({"type": "waitForSelector", "selector": "#status"})
            act({"type": "scroll", "x": 0, "y": 100})
            page = act({"type": "navigate", "url": base + "/browser-next"})
            assert "Stored Rust agent" in page["snapshot"]["text"]
            shot = mcp.tool("browser_observe", {"sessionId": session, "screenshot": True})
            assert shot["content"][0]["type"] == "image" and shot["content"][0]["mimeType"] == "image/jpeg"
            other = mcp.data("browser_open", {"url": base + "/browser"})
            assert "Stored empty" in other["snapshot"]["text"]
            assert mcp.data("browser_close", {"sessionId": other["sessionId"]})["closed"]
            assert mcp.data("browser_close", {"sessionId": session})["closed"]
            assert mcp.tool("browser_observe", {"sessionId": session})["isError"]
            checks.append("Interactive browser fill/click/press/scroll/wait/navigation, screenshots, isolation and close")
            cancelled = mcp.data("browser_open", {"url": base + "/browser"})["sessionId"]
            pending = mcp.request("tools/call", {"name": "browser_action", "arguments": {"sessionId": cancelled, "action": {"type": "waitForSelector", "selector": "#never-present"}}})
            time.sleep(0.2)
            mcp.send({"method": "notifications/cancelled", "params": {"requestId": pending}})
            assert mcp.tool("browser_observe", {"sessionId": cancelled})["isError"]
            checks.append("Cancelled browser action closes its session")
            # Keep one session open to verify EOF cleanup below.
            mcp.data("browser_open", {"url": base + "/browser"})
    finally:
        mcp.close()
    checks.append("Clean MCP exit on stdin EOF")

    active = MCP()
    active.request("tools/call", {"name": "scrape", "arguments": {"url": base + "/slow", "options": {"browser": "never"}}})
    time.sleep(0.2)
    active.close()
    checks.append("MCP disconnect cancels an active crawl")

    if os.name != "nt":
        proc = subprocess.Popen([binary, "scrape", base + "/slow", "--browser", "never"], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        time.sleep(0.3)
        start = time.monotonic()
        proc.send_signal(signal.SIGINT)
        assert proc.wait(timeout=8) == 130
        assert time.monotonic() - start < 7
        checks.append("CLI Ctrl-C cancels in-flight HTTP")
    print(json.dumps({"passed": len(checks), "checks": checks, "browser": args.browser}, indent=2))
finally:
    server.shutdown()
    server.server_close()
    fixture_config.cleanup()

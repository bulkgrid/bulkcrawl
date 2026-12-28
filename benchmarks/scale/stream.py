"""Loopback-only deep-crawl benchmark. Run with the public Python package on PYTHONPATH."""
import argparse
import asyncio
from collections import Counter
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import statistics
import subprocess
import threading
import time

from bulkcrawl import bulkcrawl


def document(i, count, js):
    # A shallow tree with a back edge and a repeated link tests frontier deduplication.
    children = list(range(32 * i + 1, min(32 * i + 33, count)))
    links = ''.join(f'<a href="/pages/{n}">Page {n}</a>' for n in children + [0, 0])
    marker = f'Inventory record {i:06d}'
    script = ''
    if js:
        script = f"""<script>
          const stale = localStorage.getItem('record');
          localStorage.setItem('record', '{i}');
          setTimeout(() => {{
            document.querySelector('h1').textContent = stale ? 'Leaked state' : '{marker}';
            document.body.dataset.ready = 'yes';
          }}, {8 + i % 13});
        </script>"""
    return f"""<!doctype html><meta charset="utf-8"><title>Item {i}</title>
        <main><h1>{'Loading' if js else marker}</h1>
        <p>Supplier {i} has stock in the regional distribution centre.</p>
        <table><thead><tr><th>SKU</th><th>Units</th></tr></thead>
        <tbody><tr><td>SKU-{i:06d}</td><td>{17 + i}</td></tr></tbody></table>
        <pre><code>lookup({i})</code></pre>{links}</main>{script}""".encode()


class Fixture(ThreadingHTTPServer):
    daemon_threads = True
    request_queue_size = 64

    def __init__(self, count, js):
        self.count, self.js = count, js
        self.lock = threading.Lock()
        self.requests = Counter()
        self.active = self.peak = 0
        super().__init__(('127.0.0.1', 0), Handler)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path == '/robots.txt':
            return self.send_bytes(b'User-agent: *\nAllow: /\n', 'text/plain')
        path = self.path.removeprefix('/pages/')
        if not path.isdigit() or int(path) >= self.server.count:
            return self.send_error(404)
        i = int(path)
        with self.server.lock:
            self.server.requests[i] += 1
            self.server.active += 1
            self.server.peak = max(self.server.active, self.server.peak)
        try:
            time.sleep(.025)
            self.send_bytes(document(i, self.server.count, self.server.js), 'text/html')
        finally:
            with self.server.lock:
                self.server.active -= 1

    def send_bytes(self, data, kind):
        self.send_response(200)
        self.send_header('Content-Type', kind)
        self.send_header('Content-Length', str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def tree_mib():
    # Keep only numeric process data for our own tree. RSS can double count shared pages.
    ps = subprocess.run(['ps', '-axo', 'pid=,ppid=,rss='], check=True, capture_output=True, text=True)
    by_parent = {}
    for line in ps.stdout.splitlines():
        pid, parent, rss = map(int, line.split())
        by_parent.setdefault(parent, []).append((pid, rss))
    root = os.getpid()
    own = next(rss for pid, rss in by_parent[os.getppid()] if pid == root)
    def children(pid):
        return sum(rss + children(child) for child, rss in by_parent.get(pid, []))
    return round(own/1024, 2), round((own+children(root))/1024, 2)


async def measure(args):
    js = args.mode == 'browser'
    client = bulkcrawl()
    seen, errors, samples = {}, [], []
    server = Fixture(args.pages, js)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    start = time.monotonic()
    stop = threading.Event()

    def sample():
        while not stop.is_set():
            own, tree = tree_mib()
            samples.append(dict(seconds=round(time.monotonic()-start, 3), pages=len(seen), own=own, tree=tree))
            stop.wait(.2)

    monitor = threading.Thread(target=sample, daemon=True)
    monitor.start()
    try:
        options = dict(networkPolicy='local', concurrency=args.workers, useHttp=not js, httpOnly=not js, stealth=False,
                       pacingMinMs=0, pacingMaxMs=0, respectRobotsTxt=True, formats=['markdown'])
        if js:
            options['waitForSelector'] = 'body[data-ready="yes"]'
        root = f'http://127.0.0.1:{server.server_port}/pages/0'
        pages = await client.crawlDeep(root, dict(maxDepth=4, maxPages=args.pages,
                                                 crawlOptions=options, stream=True))
        async for result in pages:
            i = int(result['url'].rsplit('/', 1)[1])
            data = result.get('data') or {}
            md = (data.get('markdown') or {}).get('content', '')
            markers = [f'Inventory record {i:06d}', f'SKU-{i:06d}', f'lookup({i})', f'Supplier {i} has stock']
            if (not result['success'] or data.get('status') != 200 or i in seen
                    or not all(s in md for s in markers) or 'Leaked state' in md):
                errors.append([i, result.get('error'), md[:100]])
            seen[i] = hashlib.sha256(md.replace(f':{server.server_port}/', ':PORT/').encode()).hexdigest()
            if len(seen) % 128 == 0:
                print(len(seen), 'pages', len(errors), 'errors', round(time.monotonic()-start, 2), 's', flush=True)
        elapsed = time.monotonic()-start
    finally:
        await client.close()
        stop.set()
        monitor.join()
        server.shutdown()
        server.server_close()
        thread.join()
    assert samples
    def medians(field):
        parts = [[] for _ in range(4)]
        for t in samples:
            parts[min(3, t['pages']*4//args.pages)].append(t[field])
        return [round(statistics.median(part), 2) if part else None for part in parts]
    result = dict(mode=args.mode, workers=args.workers, pages=len(seen), seconds=elapsed,
                  perSecond=len(seen)/elapsed, requests=sum(server.requests.values()),
                  peakActive=server.peak, peakTreeMiB=max(t['tree'] for t in samples),
                  treeQuarterMiB=medians('tree'), ownQuarterMiB=medians('own'),
                  errors=errors, missing=len(set(range(args.pages)).difference(seen)))
    print(json.dumps({**result, 'errors': errors[:3]}))
    args.output.write_text(json.dumps(dict(**result, samples=samples, hashes=seen), indent=2))
    assert not errors and set(seen)==set(range(args.pages))
    assert server.requests == Counter(range(args.pages))
    assert server.peak <= args.workers


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('mode', choices=['http', 'browser'])
    parser.add_argument('output', type=Path)
    parser.add_argument('--pages', type=int, default=1025, choices=range(1, 20001), metavar='N')
    parser.add_argument('--workers', type=int, default=4, choices=range(1, 33), metavar='N')
    asyncio.run(measure(parser.parse_args()))

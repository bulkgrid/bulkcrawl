"""Offline release checks. Run after building the release CLI and loopback example."""
import argparse
import contextlib
import http.client
import json
import math
import os
import pathlib
import platform
import resource
import secrets
import selectors
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

ROOT = pathlib.Path(__file__).resolve().parents[2]
MIB = 1024**2
CLOCK = time.monotonic


def check(ok, reason):
    if not ok:
        raise RuntimeError(reason)


class Fixture(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        kind, _, number = self.path[1:].partition("/")
        if not number.isdecimal() or kind not in ("http", "js", "data"):
            self.send_error(404)
            return
        if kind == "data":
            time.sleep(0.12)
            body = f"<h2>Survey results {number}</h2><p>All samples passed the final inspection.</p>"
        else:
            body = f"""<!doctype html><meta charset="utf-8"><title>Water report</title>
            <base href="/archive/"><link rel="canonical" href="/permanent/{number}">
            <nav><a href="directory">Directory menu</a></nav>
            <main><h1>Field report {number}</h1>
            <p>Stations measure dissolved oxygen in the river at regular intervals.</p>
            <table><tr><th>Station</th><th>Depth</th></tr>
            <tr><td>Ålesund</td><td>24 metres</td></tr></table>
            <pre><code>sample_count = 17</code></pre>
            <a href="methods">Sampling methods</a></main>
            <script>const discarded = "Internal tracking script"</script>"""
            if kind == "js":
                body += f"""<script>fetch('/data/{number}').then(r=>r.text()).then(html=>
                    document.querySelector('main').insertAdjacentHTML('beforeend',html))</script>"""
        payload = body.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(payload)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(payload)


def quality(result, origin, mode, number):
    check(result.get("success"), str(result)[:400])
    page = result["data"]
    text = page["markdown"]["content"]
    required = [f"# Field report {number}", "dissolved oxygen", "Ålesund", "24 metres",
                "sample_count = 17", "Sampling methods"]
    if mode == "js":
        required += [f"## Survey results {number}", "All samples passed the final inspection."]
    for item in required:
        found = item in text.splitlines() if item.startswith("#") else item in text
        check(found, f"Missing {item!r} in {text[:500]}")
    for item in ("Directory menu", "Internal tracking script"):
        check(item not in text, f"Unwanted content: {item}")
    links = {link["href"] for link in page["links"]}
    for name in ("directory", "methods"):
        check(f"{origin}/archive/{name}" in links, f"Lost or misresolved {name} in {links}")


def rss(pid):
    """Sample the server and its descendants. Shared mappings can be counted twice."""
    if sys.platform == "darwin":
        import psutil
        try:
            root = psutil.Process(pid)
            group = [root, *root.children(recursive=True)]
        except psutil.NoSuchProcess:
            return 0
        total = 0
        for proc in group:
            with contextlib.suppress(psutil.NoSuchProcess):
                total += proc.memory_info().rss
        return total / MIB
    children = {}
    for stat in pathlib.Path("/proc").glob("[0-9]*/stat"):
        try:
            fields = stat.read_text().rsplit(")", 1)[1].split()
            children.setdefault(int(fields[1]), []).append((int(stat.parent.name), int(fields[21])))
        except (OSError, UnicodeError):
            continue  # process exited during sampling
    def size(p):
        return sum(pages + size(child) for child, pages in children.get(p, ()))
    own = next((pages for group in children.values() for p, pages in group if p == pid), 0)
    return (own + size(pid)) * os.sysconf("SC_PAGE_SIZE") / MIB


def cpu():
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)
    return usage.ru_utime + usage.ru_stime


def request(port, key, body=None):
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=30)
    try:
        if body is None:
            connection.request("GET", "/health")
        else:
            connection.request("POST", "/v1/scrape", json.dumps(body),
                               {"Content-Type": "application/json", "x-api-key": key})
        response = connection.getresponse()
        data = response.read()
        check(response.status == 200, f"HTTP {response.status}: {data[:300]}")
        return json.loads(data)
    finally:
        connection.close()


def session(binary, origin, mode, count, container=False):
    key = secrets.token_hex(24)
    samples, times, checkpoints = [], [], []
    done = threading.Event()
    start_cpu = cpu()
    with tempfile.TemporaryDirectory() as work:
        bind = f"0.0.0.0:{int(os.environ['PORT'])}" if container else "127.0.0.1:0"
        start = CLOCK()
        server = subprocess.Popen([binary, "serve", "--bind", bind, "--allow-private"],
                                  cwd=work, stderr=subprocess.PIPE, text=True,
                                  env=dict(os.environ, BULKCRAWL_API_KEY=key))

        def monitor():
            while not done.is_set():
                samples.append(rss(server.pid))
                done.wait(0.05)

        thread = threading.Thread(target=monitor, daemon=True)
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(server.stderr, selectors.EVENT_READ)
                check(selector.select(15), "REST startup timed out")
            banner = server.stderr.readline().strip()
            check(banner.startswith("Bulkcrawl listening on http://" + bind.rsplit(":", 1)[0] + ":"), banner)
            port = int(banner.rsplit(":", 1)[1])
            check(request(port, key) == {"status": "ok"}, "Unhealthy REST listener")
            ready = CLOCK() - start
            thread.start()
            for i in range(count):
                begin = CLOCK()
                page = request(port, key, {
                    "url": f"{origin}/{mode}/{i}",
                    "options": {"browser": "always" if mode == "js" else "never",
                                "stealth": False, "formats": ["markdown", "links"], "timeout": 20000}
                })
                times.append((CLOCK() - begin) * 1000)
                quality(page, origin, mode, i)
                if i == 0:
                    first_peak = max([rss(server.pid), *samples])
                if (i + 1) % max(1, count // 80) == 0:
                    checkpoints.append(rss(server.pid))
        finally:
            done.set()
            if thread.ident:
                thread.join()
            server.terminate()
            try:
                status = server.wait(timeout=15)
            except subprocess.TimeoutExpired:
                server.kill()
                server.wait()
                raise
            server.stderr.close()
    check(status == 0, f"REST shutdown returned {status}")
    check(samples and min(checkpoints) > 0 and max(samples) > 0, "Invalid RSS measurement")
    warm = sorted(times[1:])
    width = max(1, len(checkpoints) // 4)
    baseline = statistics.median(checkpoints[width:2 * width])
    end = statistics.median(checkpoints[-width:])
    return dict(pages=count, healthMs=ready * 1000, firstMs=times[0], firstPeakMiB=first_peak,
                warmMedianMs=statistics.median(warm), warmP95Ms=warm[math.ceil(0.95 * len(warm)) - 1],
                peakMiB=max(first_peak, max(samples), max(checkpoints)), cpuSeconds=cpu() - start_cpu,
                secondQuarterMiB=baseline, lastQuarterMiB=end, growthMiB=end - baseline,
                rssMiB=checkpoints)


def loopback(binary, mode, pages):
    with tempfile.TemporaryFile() as output:
        with subprocess.Popen([binary, str(pages), mode, "8"], stdout=output) as child:
            deadline = CLOCK() + 180
            try:
                while True:
                    pid, status, usage = os.wait4(child.pid, os.WNOHANG)
                    if pid:
                        break
                    check(CLOCK() < deadline, f"{mode} benchmark timed out")
                    time.sleep(0.05)
            except BaseException:
                child.kill()
                raise
            child.returncode = os.waitstatus_to_exitcode(status)
            check(child.returncode == 0, f"{mode} benchmark failed")
        output.seek(0)
        data = json.load(output)
    check(data["pages"] == data["requests"] == pages and data["mode"] == mode and
          (data["markdownBytes"] > 0) == (mode == "markdown"), "Incomplete loopback run")
    return dict(data, cpuSeconds=usage.ru_utime + usage.ru_stime,
                peakMiB=usage.ru_maxrss / (MIB if sys.platform == "darwin" else 1024))


# Conservative absolute budgets for a shared Linux runner. Keep each dimension independent.
BUDGETS = {
    "links": {"minPagesPerSecond": 6500, "cpuMsPerPage": 0.30, "peakMiB": 160},
    "markdown": {"minPagesPerSecond": 4500, "cpuMsPerPage": 0.40, "peakMiB": 160},
    "http": {"healthMs": 1000, "warmP95Ms": 30, "cpuMsPerPage": 12,
             "peakMiB": 100, "growthMiB": 16},
    "js": {"healthMs": 1000, "firstMs": 5000, "warmP95Ms": 2000,
           "cpuMsPerPage": 650, "peakMiB": 1100, "growthMiB": 96},
}


def evaluate(runs):
    summary, failures = {}, []
    for mode, rows in runs.items():
        summary[mode] = {}
        for metric, limit in BUDGETS[mode].items():
            if metric == "cpuMsPerPage":
                values = [1000 * r["cpuSeconds"] / r["pages"] for r in rows]
            elif metric == "minPagesPerSecond":
                values = [r["pagesPerSecond"] for r in rows]
            else:
                values = [r[metric] for r in rows]
            # Do not let a short run mask a leak or high-water mark in a long one.
            value = (max if metric in ("peakMiB", "growthMiB") else statistics.median)(values)
            summary[mode][metric] = value
            minimum = metric == "minPagesPerSecond"
            if not all(map(math.isfinite, values)) or (value < limit if minimum else value > limit):
                failures.append(f"{mode} {metric} = {value:.3f}, budget {limit}")
    return summary, failures


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=pathlib.Path, default=ROOT / "target/release/bulkcrawl")
    parser.add_argument("--loopback", type=pathlib.Path, default=ROOT / "target/release/examples/loopback")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--soak", action="store_true", help="Also test 480 JS and 12,000 HTTP reads")
    parser.add_argument("--modes", nargs="+", choices=list(BUDGETS), default=list(BUDGETS))
    parser.add_argument("--report", type=pathlib.Path, default=ROOT / "reports/regression.json")
    parser.add_argument("--container", action="store_true", help="Isolated Linux container with only loopback")
    args = parser.parse_args()
    if args.rounds < 1:
        parser.error("--rounds must be positive")
    if args.container:
        # Docker Desktop can also expose disabled virtual tunnel devices.
        active = {f.parent.name for f in pathlib.Path("/sys/class/net").glob("*/flags")
                  if int(f.read_text(), 16) & 1}  # IFF_UP
        check(active == {"lo"}, "Use --network none for the container test")
        check(0 < int(os.environ["PORT"]) <= 65535, "Invalid PORT")
    report = dict(platform=platform.platform(), architecture=platform.machine(),
                  budgets=BUDGETS, rounds=args.rounds, soak=args.soak, runs={})
    args.report.parent.mkdir(parents=True, exist_ok=True)
    with ThreadingHTTPServer(("127.0.0.1", 0), Fixture) as fixture:
        threading.Thread(target=fixture.serve_forever, daemon=True).start()
        origin = f"http://127.0.0.1:{fixture.server_port}"
        try:
            for mode in args.modes:
                rows = report["runs"][mode] = []
                for i in range(args.rounds):
                    if mode in ("links", "markdown"):
                        row = loopback(args.loopback.resolve(), mode, 100000)
                    else:
                        count = 16 if mode == "js" else 200
                        row = session(args.binary.resolve(), origin, mode, count, args.container)
                    rows.append(row)
                    print(f"{mode} {i + 1}: {row['pages']} pages, {row['peakMiB']:.1f} MiB", flush=True)
                if args.soak and mode in ("http", "js"):
                    count = 480 if mode == "js" else 12000
                    report.setdefault("soakRuns", {})[mode] = [
                        session(args.binary.resolve(), origin, mode, count, args.container)]
            report["summary"], report["failures"] = evaluate(report["runs"])
            if args.soak:
                report["soakSummary"], errors = evaluate(report.get("soakRuns", {}))
                report["failures"].extend(f"soak {error}" for error in errors)
        except Exception as exc:
            report["failures"] = [str(exc)]
            raise
        finally:
            fixture.shutdown()
            if args.container:
                cgroup = pathlib.Path("/sys/fs/cgroup")
                report["containerPeakMiB"] = int((cgroup / "memory.peak").read_text()) / MIB
                report["containerCpuSeconds"] = int(dict(line.split() for line in
                    (cgroup / "cpu.stat").read_text().splitlines())["usage_usec"]) / 1e6
            args.report.write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report["summary"], indent=2))
    check(not report["failures"], "\n".join(report["failures"]))


if __name__ == "__main__":
    main()

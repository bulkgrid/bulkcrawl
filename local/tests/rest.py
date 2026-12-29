"""Offline end-to-end REST and optional SDK tests. All network traffic is loopback."""

import argparse
import concurrent.futures
import contextlib
import http.client
import http.server
import json
import os
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

ROOT = Path(__file__).resolve().parents[2]
KEY = "test-local-key"
CLOUD_KEY = "test-cloud-key"
env = dict(os.environ, PROXY="", NO_PROXY="localhost,127.0.0.1")
env.pop("BULKCRAWL_API_KEY", None)
env.pop("BULKGRID_API_KEY", None)
seen = []
leaks = []
started = threading.Event()
release = threading.Event()
barrier = threading.Barrier(2, timeout=8)


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_):
        pass

    def send(self, code, body, headers=None, mime="application/json"):
        wire = (json.dumps(body) if mime == "application/json" else body).encode()
        self.send_response(code)
        self.send_header("Content-Type", mime + "; charset=utf-8")
        self.send_header("Content-Length", str(len(wire)))
        for k, v in (headers or {}).items():
            self.send_header(k, v)
        self.end_headers()
        with contextlib.suppress(BrokenPipeError, ConnectionResetError):
            self.wfile.write(wire)

    def do_GET(self):
        if self.path.startswith("/api/v1/"):
            return self.cloud()
        if self.headers.get("x-api-key") or self.headers.get("authorization"):
            leaks.append(self.path)
        if self.path == "/robots.txt":
            return self.send(200, "User-agent: *\nAllow: /\n", mime="text/plain")
        if self.path == "/slow":
            started.set()
            release.wait(timeout=8)
        if self.path.startswith("/parallel/"):
            try:
                barrier.wait()
            except threading.BrokenBarrierError:
                return self.send(503, {})
        if self.path == "/missing":
            return self.send(404, "missing", mime="text/plain")
        body = """<!doctype html><title>Inventory</title><main>
          <h1>Inventory</h1><p>This document describes the local fruit inventory and delivery dates.</p>
          <a href="/docs/one">Open first section</a><a href="/other">Leave section</a>
          <script>setTimeout(()=>document.querySelector('main').insertAdjacentHTML(
             'beforeend','<h2>Rendered inventory</h2>'),80)</script></main>"""
        self.send(200, body, mime="text/html")

    def do_POST(self):
        self.cloud()

    def cloud(self):
        url = urlsplit(self.path)
        path = url.path.removeprefix("/api/v1/")
        key = self.headers.get("x-api-key")
        if key != CLOUD_KEY or self.headers.get("authorization"):
            return self.send(401, {"error": "Unauthorized"})
        body = self.rfile.read(int(self.headers.get("content-length", "0")))
        data = json.loads(body) if body else {}
        seen.append((self.command, path))
        if self.command == "POST":
            if path == "runs/run/cancel":
                return self.send(200, {"success": True})
            if path in ("crawl", "deep-crawl", "map", "extract"):
                if data.get("type") != path.replace("-", "_"):
                    return self.send(400, {})
                field = "urls" if path in ("crawl", "extract") else "url"
                if data.get(field) != ([origin] if field == "urls" else origin):
                    return self.send(400, {})
                if path == "extract" and (data.get("query") != "title" or not data.get("schema")):
                    return self.send(400, {})
                return self.send(200, {"id": "run", "status": "pending", "type": data["type"]})
        elif path == "runs/run":
            return self.send(200, {"id": "run", "status": "completed",
                                   "result_data": {"success": True, "links": [{"url": origin}]}})
        elif path == "runs/pending":
            return self.send(200, {"id": "pending", "status": "processing"})
        elif path in ("runs/failed", "runs/cancelled"):
            return self.send(200, {"id": "run", "status": path.split("/")[1]})
        elif path == "runs/run/results" and parse_qs(url.query) == {"page": ["1"], "limit": ["50"]}:
            return self.send(200, {"page": 1, "limit": 50, "total": 2, "results": [
                {"id": "a/b", "url": origin, "status_code": 200, "links": [{"href": origin}]},
                {"id": "missing", "url": origin + "/missing", "status_code": 404},
            ]})
        elif path == "runs/run/results" and parse_qs(url.query) == {"page": ["2"], "limit": ["1"]}:
            return self.send(200, {"page": 2, "limit": 1, "total": 2, "results": [{"id": "a/b"}]})
        elif path == "runs/run/results/a%2Fb/content" and parse_qs(url.query) == {
            "type": ["markdown"]
        }:
            return self.send(200, "# Inventory 🦀", mime="text/markdown")
        elif path == "runs/limited":
            return self.send(
                429,
                {"error": CLOUD_KEY, "code": "RATE_LIMIT"},
                {"Retry-After": "3", "x-request-id": "abc"},
            )
        elif path == "runs/moved":
            return self.send(307, {}, {"Location": origin + "/never"})
        elif path == "runs/bad":
            return self.send(200, "invalid", mime="text/plain")
        return self.send(400, {"error": "Unexpected request"})


@contextlib.contextmanager
def serve(*args, key=KEY):
    # A browser child can retain an inherited pipe after the server exits.
    # Read a regular file so log inspection never has to wait for pipe EOF.
    # On Windows the OS removes this file when the last inherited handle
    # closes, even if a browser helper is still exiting after the server.
    with tempfile.TemporaryFile(prefix="bulkcrawl-rest-", buffering=0) as log:
        proc = subprocess.Popen(
            [binary, "serve", "--bind", "127.0.0.1:0", *args],
            env=env if key is None else dict(env, BULKCRAWL_API_KEY=key),
            stderr=log,
        )
        try:
            deadline = time.monotonic() + 15
            banner = b""
            while True:
                if os.fstat(log.fileno()).st_size > len(banner):
                    log.seek(0)
                    banner = log.read()
                if b"\n" in banner or proc.poll() is not None:
                    break
                if time.monotonic() >= deadline:
                    raise TimeoutError("REST server did not announce its address")
                time.sleep(0.02)
            banner = banner.partition(b"\n")[0]
            assert b"listening on http://127.0.0.1:" in banner, "Missing REST server address"
            yield banner.decode().strip().split()[-1]
        finally:
            try:
                if os.name == "nt" and proc.poll() is None:
                    # TerminateProcess alone leaves the test server's Chrome
                    # children running. Only stop this fixture's process tree.
                    subprocess.run(["taskkill", "/PID", str(proc.pid), "/T", "/F"],
                                   check=True, timeout=15, stdout=subprocess.DEVNULL)
                else:
                    proc.terminate()
                status = proc.wait(timeout=15)
            finally:
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(timeout=5)
            log.seek(0)
            assert KEY.encode() not in log.read()
            if os.name != "nt":
                assert status == 0, status


def call(base, path, body=None, *, status=200, key=KEY, headers=None, method=None, chunked=False):
    conn = http.client.HTTPConnection("127.0.0.1", urlsplit(base).port, timeout=22)
    try:
        h = {"Content-Type": "application/json"}
        if key:
            h["x-api-key"] = key
        wire = (
            body
            if isinstance(body, bytes)
            else json.dumps(body).encode()
            if body is not None
            else None
        )
        conn.request(
            method or ("GET" if body is None else "POST"),
            path,
            [wire] if chunked else wire,
            {**h, **(headers or {})},
            encode_chunked=chunked,
        )
        response = conn.getresponse()
        text = response.read().decode()
        assert response.status == status, (path, status, response.status, text[:175])
        assert response.headers.get("x-request-id")
        assert KEY not in text
        if status == 429:
            assert response.headers["retry-after"] == "1"
        value = json.loads(text)
        if args.validate:
            if status >= 400:
                schema = spec["components"]["schemas"]["Error"]
            else:
                route = spec["paths"][path]["get" if body is None else "post"]
                schema = route["responses"][str(status)]["content"]["application/json"]["schema"]
            Draft202012Validator({"components": spec["components"], **schema}).validate(value)
        return value
    finally:
        conn.close()


def check():
    for flags in (["--bind", "0.0.0.0:0"], ["--allow-private"], ["--max-concurrency", "0"]):
        denied = subprocess.run(
            [binary, "serve", *flags], env=env, capture_output=True, timeout=8, check=False
        )
        assert denied.returncode != 0
    target = {"url": origin + "/docs", "options": {"browser": "never", "stealth": False}}
    with serve(key=None) as base:
        assert call(base, "/health", key=None) == {"status": "ok"}
        call(base, "/v1/scrape", target, status=403, key=None)
        call(base, "/v1/crawl", target, status=403, key=None)
        call(
            base,
            "/v1/scrape",
            target,
            status=403,
            key=None,
            headers={"Origin": "https://example.org"},
        )
    with serve("--allow-private", "--max-concurrency", "2") as base:
        assert call(base, "/health", key=None)["status"] == "ok"
        call(base, "/v1/scrape", target, key=None, status=401)
        call(base, "/v1/scrape", target, key="wrong", status=401)
        call(base, "/v1/scrape", target, headers={"Authorization": "Bearer " + KEY}, status=401)
        assert spec == call(
            base, "/openapi.json", key=None, headers={"Authorization": "Bearer " + KEY}
        )
        call(base, "/v1/missing", status=404)
        call(base, "/v1/scrape", status=405)
        call(base, "/v1/scrape", b"{", status=400)
        for obj in [
            dict(target, options={"networkPolicy": "local"}),
            dict(target, options={"timeout": 0}),
            {"url": "file:///bad"},
            {"url": "http://user:pass@localhost/"},
            dict(target, proxy="bad"),
        ]:
            call(base, "/v1/scrape", obj, status=400)
        call(base, "/v1/scrape", target, status=415, headers={"Content-Type": "text/plain"})
        for chunked in (False, True):
            call(base, "/v1/scrape", b"x" * 65537, status=413, chunked=chunked)
        call(base, "/v1/scrape", {"url": "http://169.254.169.254/"}, status=403)
        call(base, "/v1/crawl", dict(target, maxPages=101), status=400)
        call(base, "/v1/map", {"url": origin, "limit": 0}, status=400)
        call(base, "/v1/map", {"url": origin}, status=403)
        page = call(base, "/v1/scrape", target, chunked=True)
        assert page["success"] and "Inventory" in page["data"]["markdown"]["content"]
        formats = ["text", "rawHtml", "cleanHtml", "links", "markdown"]
        full = dict(target, options={**target["options"], "formats": formats})
        data = call(base, "/v1/scrape", full)["data"]
        assert all(data.get(fmt) for fmt in formats)
        assert not call(base, "/v1/scrape", dict(target, url=origin + "/missing"))["success"]
        pages = call(base, "/v1/crawl", dict(target, maxPages=2, maxDepth=1))["pages"]
        assert {p["url"] for p in pages} == {origin + "/docs", origin + "/docs/one"}, pages
        if args.browser:
            options = {
                "browser": "always",
                "stealth": False,
                "waitForSelector": "main h2",
                "timeout": 15000,
            }
            with concurrent.futures.ThreadPoolExecutor(2) as pool:
                tasks = [
                    pool.submit(
                        call,
                        base,
                        "/v1/scrape",
                        {"url": origin + f"/parallel/{i}", "options": options},
                    )
                    for i in range(2)
                ]
                for task in tasks:
                    data = task.result()
                    assert (
                        data["success"]
                        and "Rendered inventory" in data["data"]["markdown"]["content"]
                    ), data
        if args.sdks:
            check_sdks(base)
        assert not leaks, leaks

    with (
        serve("--allow-private", "--max-concurrency", "1", "--request-timeout-ms", "600") as base,
        concurrent.futures.ThreadPoolExecutor(1) as pool,
    ):
        before = time.monotonic()
        slow = pool.submit(call, base, "/v1/scrape", dict(target, url=origin + "/slow"), status=504)
        assert started.wait(timeout=5)
        call(base, "/v1/scrape", target, status=429)
        assert call(base, "/health")["status"] == "ok"
        assert slow.result()["code"] == "DEADLINE_EXCEEDED"
        assert time.monotonic() - before < 3, "Deadline did not interrupt the stalled fetch"
        release.set()
        assert call(base, "/v1/scrape", target)["success"]
    print("REST checks passed", "with Chrome" if args.browser else "", flush=True)


def check_sdks(base):
    config = dict(
        env,
        BULKCRAWL_TEST_URL=base,
        BULKCRAWL_FIXTURE_URL=origin,
        BULKCRAWL_API_KEY=KEY,
        BULKGRID_API_KEY=CLOUD_KEY,
    )
    cases = [
        [sys.executable, "-B", str(args.sdk_tests / "python_client.py")],
        ["node", str(args.sdk_tests / "node-client.cjs")],
        [
            "cargo",
            "test",
            "--locked",
            "--manifest-path",
            str(args.rust_manifest),
            "--test",
            "transport",
            "--",
            "--ignored",
        ],
    ]
    for cmd in cases:
        seen.clear()
        subprocess.run(cmd, cwd=ROOT, env=config, check=True, timeout=300)
        for path in ["crawl", "deep-crawl", "map", "extract", "runs/run/cancel"]:
            assert ("POST", path) in seen, path
        assert ("GET", "runs/run/results/a%2Fb/content") in seen
        assert not leaks, leaks


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument(
        "--binary",
        default=ROOT / "target" / "release" / ("bulkcrawl.exe" if os.name == "nt" else "bulkcrawl"),
    )
    parser.add_argument("--browser", action="store_true")
    parser.add_argument("--sdks", action="store_true")
    parser.add_argument("--sdk-tests", type=Path, default=ROOT / "tests")
    parser.add_argument("--rust-manifest", type=Path, default=ROOT / "Cargo.toml",
                        help="Use the extracted Rust SDK when checking packaged clients")
    parser.add_argument(
        "--validate", action="store_true", help="Validate responses using jsonschema"
    )
    args = parser.parse_args()
    spec = json.loads((ROOT / "local/src/openapi.json").read_bytes())
    if args.validate:
        from jsonschema import Draft202012Validator

    binary = str(Path(args.binary).resolve())
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Fixture)
    origin = f"http://127.0.0.1:{server.server_port}"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        check()
    finally:
        release.set()
        server.shutdown()
        server.server_close()

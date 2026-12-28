"""Exercise the examples against packages installed outside the source tree."""
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import os
from pathlib import Path
import shutil
import subprocess
from threading import Thread

ROOT = Path(__file__).resolve().parents[1]


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path not in ('/one', '/two'):
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header('Content-Type', 'text/html; charset=utf-8')
        self.end_headers()
        self.wfile.write(f'<html><body><h1>Article {self.path[1:]}</h1></body></html>'.encode())


def check_example(directory, command, name):
    directory = Path(directory)
    shutil.copyfile(ROOT/'examples'/name, directory/name)
    env = os.environ.copy()
    for key in ('NODE_PATH', 'PYTHONPATH', 'BULKCRAWL_TEST_PROXY'):
        env.pop(key, None)
    with ThreadingHTTPServer(('127.0.0.1', 0), Handler) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            expected = {f'http://127.0.0.1:{server.server_port}/{slug}': '# Article '+slug
                        for slug in ['one', 'two']}
            result = subprocess.run([*command, name, *expected], cwd=directory, env=env,
                                    stdout=subprocess.PIPE, text=True, timeout=60, check=True)
            rows = [json.loads(line) for line in result.stdout.splitlines()]
            if len(rows) != len(expected) or {r['url']: r['markdown'].strip() for r in rows} != expected:
                raise RuntimeError(f'Unexpected streamed article output from {name}')
        finally:
            server.shutdown()
            thread.join()

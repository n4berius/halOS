"""A stand-in for SearXNG: finds one thing, and says that another search site didn't answer."""
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        url = urlsplit(self.path)
        q = parse_qs(url.query).get("q", [""])[0]
        found = {"results": [{"title": "About " + q, "url": "https://example.org/", "content": "A stand-in result."}],
                 "unresponsive_engines": [["duckduckgo", "CAPTCHA"]]}
        body = json.dumps(found).encode() if url.path == "/search" else b"OK"
        self.send_response(200)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *args):
        pass


host, _, port = os.environ["FAKE_LISTEN"].partition(",")[0].rpartition(":")
ThreadingHTTPServer((host, int(port)), Handler).serve_forever()

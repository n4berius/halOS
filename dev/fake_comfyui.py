"""A stand-in for ComfyUI: it says what it was sent, sets a cookie that must not arrive, and echoes
what comes over an upgraded connection."""
import json
import os
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def answer(self):
        if self.headers.get("upgrade"):
            self.send_response(101)
            self.send_header("Upgrade", "websocket")
            self.send_header("Connection", "Upgrade")
            self.end_headers()
            while data := self.connection.recv(4096):
                self.connection.sendall(data)
            self.close_connection = True
            return
        self.rfile.read(int(self.headers.get("content-length") or 0))
        body = json.dumps({"headers": [k.lower() for k in self.headers.keys()]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Set-Cookie", "halos_session=stolen; Path=/")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    do_GET = do_POST = answer

    def log_message(self, *args):
        pass


host, _, port = os.environ["FAKE_LISTEN"].partition(",")[0].rpartition(":")
ThreadingHTTPServer((host, int(port)), Handler).serve_forever()

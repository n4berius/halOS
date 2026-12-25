#!/usr/bin/env python3
"""Starts loom-serve for halOS and stands in front of it.

loom-serve takes its settings from flags and files, and halOS gives an engine variables. It also
answers before its model is built, and on the same port it lets anyone register or remove models.
So it listens inside the container only, and this passes on the few requests that use the model,
once the model is ready.
"""

import http.client
import json
import os
import signal
import subprocess
import sys
import threading
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

INSIDE = 18099
# Settings in halOS, and the field of loom-serve's deployment document each one is.
SETTINGS = {
    "LOOM_CONTEXT": "context_capacity",
    "LOOM_SESSIONS": "max_sessions",
    "LOOM_MAX_TOKENS": "max_tokens",
}
LARGEST = 8 << 20  # loom-serve's own limit for a request


def say(text):
    print(f"loom: {text}", file=sys.stderr, flush=True)


def deployment(env):
    """What loom-serve is to run: the package's card, with what was chosen in halOS."""
    card = os.path.join(env["LOOM_MODEL"], "model.json")
    with open(card, encoding="utf-8") as f:
        name = json.load(f)["model"]["id"]
    model = {"path": card}
    if env.get("LOOM_PRESET"):
        model["preset"] = env["LOOM_PRESET"]
    definition = {"kind": "text"}
    definition.update({field: int(env[k]) for k, field in SETTINGS.items() if env.get(k)})
    return {"name": name, "model": model, "definition": definition}


def command(env, document):
    cmd = ["loom-serve", f"--device={env.get('LOOM_DEVICE') or 'amdgpu'}",
           f"--listen=127.0.0.1:{INSIDE}", f"--model={document}"]
    if env.get("LOOM_MEMORY_GIB"):
        cmd.append(f"--memory_bytes={int(env['LOOM_MEMORY_GIB']) << 30}")
    if env.get("LOOM_DEVICE") == "task":  # the CPU, for halOS's own test
        cmd.append("--pool_backing=fixed")
    return cmd


def ask(path):
    c = http.client.HTTPConnection("127.0.0.1", INSIDE, timeout=5)
    try:
        c.request("GET", path)
        return json.loads(c.getresponse().read())
    finally:
        c.close()


def wait_until_built(server, name):
    while server.poll() is None:
        try:
            for m in ask("/v1/status")["data"]:
                state = m["loom"]["registration"]
                if state == "ready":
                    return
                if state == "failed":
                    why = m["loom"].get("error", {}).get("message", "no reason given")
                    sys.exit(f"loom: {name} can't run here: {why}")
        except (OSError, ValueError, KeyError, http.client.HTTPException):
            pass
        time.sleep(1)
    sys.exit(f"loom: loom-serve stopped with {server.returncode}")


def allowed(method, path):
    if method == "GET":
        return path in ("/metrics", "/v1/models") or path.startswith("/v1/models/")
    return path in ("/v1/chat/completions", "/v1/chat/completions/input_tokens")


class Front(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    name = ""

    def log_message(self, *args):
        pass

    def answer(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(data)

    def refuse(self, status, why):
        self.answer(status, {"error": {"message": why}})

    def do_GET(self):
        self.pass_on("GET")

    def do_POST(self):
        self.pass_on("POST")

    def pass_on(self, method):
        self.close_connection = True
        path = self.path.split("?", 1)[0]
        if method == "GET" and path == "/health":
            return self.answer(200, {"status": "ok"})
        # Dot segments and escapes could name another page than the one checked.
        if "%" in path or "/." in path or not allowed(method, path):
            return self.refuse(404, "This engine answers /v1/chat/completions and /v1/models.")
        body, headers = None, {}
        if method == "POST":
            try:
                length = int(self.headers["Content-Length"])
                if not 0 <= length <= LARGEST:
                    return self.refuse(413, "That request is too long.")
                request = json.loads(self.rfile.read(length))
                # One model runs, so whatever an app calls it means this one.
                request["model"] = self.name
            except (TypeError, ValueError, KeyError):
                return self.refuse(400, "The request must be a JSON object with its length.")
            body = json.dumps(request).encode()
            headers["Content-Type"] = "application/json"
        self.relay(method, path, body, headers)

    def relay(self, method, path, body, headers):
        up = http.client.HTTPConnection("127.0.0.1", INSIDE)
        try:
            up.request(method, path, body, headers)
            answer = up.getresponse()
            self.send_response(answer.status)
            self.send_header("Content-Type", answer.headers.get("Content-Type", "application/json"))
            self.send_header("Transfer-Encoding", "chunked")
            self.send_header("Connection", "close")
            self.end_headers()
            while piece := answer.read1(65536):
                self.wfile.write(b"%x\r\n%s\r\n" % (len(piece), piece))
                self.wfile.flush()
            self.wfile.write(b"0\r\n\r\n")
        except (OSError, http.client.HTTPException) as e:
            # An app that went away: closing the connection to loom-serve stops its work.
            say(f"{path}: {e}")
        finally:
            up.close()


def main():
    env = os.environ
    if not env.get("LOOM_MODEL"):
        sys.exit("loom: no model is chosen")
    spec = deployment(env)
    document = "/tmp/halos-serve.json"
    with open(document, "w", encoding="utf-8") as f:
        json.dump(spec, f)
    server = subprocess.Popen(command(env, document))

    def stop(*_):
        server.terminate()
        try:
            server.wait(30)
        except subprocess.TimeoutExpired:
            server.kill()
        os._exit(0)

    signal.signal(signal.SIGTERM, stop)
    signal.signal(signal.SIGINT, stop)
    try:
        wait_until_built(server, spec["name"])
    except SystemExit:
        server.terminate()
        raise
    Front.name = spec["name"]
    front = ThreadingHTTPServer(("0.0.0.0", int(env.get("LOOM_PORT") or 8735)), Front)
    front.daemon_threads = True
    threading.Thread(target=front.serve_forever, daemon=True).start()
    say(f"{spec['name']} is ready")
    code = server.wait()
    sys.exit(f"loom: loom-serve stopped with {code}")


if __name__ == "__main__":
    main()

"""A stand-in for the Folding@home client: it answers on its websocket with its state, does what it
is told, keeps that in its folder, and then "folds" one unit."""
import base64
import hashlib
import json
import os
import struct
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

DATA = json.loads(os.environ["FAKE_MOUNTS"])["/data"]
KEPT = os.path.join(DATA, "kept.json")
GPU = "gpu:c5:00:00"


def kept():
    try:
        with open(KEPT) as f:
            return json.load(f)
    except OSError:
        return {"config": {"user": "Anonymous", "team": 0, "passkey": "", "cause": "any"},
                "group": {"paused": True, "finish": False, "cpus": 3, "gpus": {}}, "told": []}


def state(k):
    folding = not k["group"]["paused"] and k["group"]["gpus"].get(GPU, {}).get("enabled")
    unit = {"id": "unit-1", "state": "RUN", "wu_progress": 0.42, "ppd": 1288660}
    units = [unit] if folding else []
    if folding and os.path.exists(os.path.join(DATA, "fail-core")):
        units = [{"id": "unit-1", "state": "CORE", "retries": 1, "progress": 1.0}]
    if folding and os.path.exists(os.path.join(DATA, "fail-work")):
        k["looks"] = k.get("looks", 0) + 1
        with open(KEPT, "w") as f:
            json.dump(k, f)
        units = [{"id": "lost-%d" % k["looks"], "state": "RUN", "wu_progress": 0.0}]
    info = {"version": "8.5.6", "gpus": {GPU: {"supported": True, "description": "Strix Halo"}}}
    if k.get("account"):
        info.update(account="an-account", mach_name=k["account"])
    return {"info": info,
            "config": k["config"], "groups": {"": {"config": k["group"]}}, "units": units}


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def do_GET(self):
        key = self.headers.get("sec-websocket-key")
        if not key:
            self.send_response(200)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        accept = base64.b64encode(hashlib.sha1((key + "258EAFA5-E914-47DA-95CA-C5AB0DC85B11").encode()).digest())
        self.send_response(101)
        self.send_header("Upgrade", "websocket")
        self.send_header("Connection", "Upgrade")
        self.send_header("Sec-WebSocket-Accept", accept.decode())
        self.end_headers()
        self.send(json.dumps(state(kept())).encode())
        while (message := self.message()) is not None:
            self.obey(json.loads(message))
        self.close_connection = True

    def send(self, body):
        head = bytes([0x81, len(body)]) if len(body) < 126 else bytes([0x81, 126]) + struct.pack(">H", len(body))
        self.wfile.write(head + body)

    def message(self):
        head = self.rfile.read(2)
        if len(head) < 2:
            return None
        length = head[1] & 127
        if length == 126:
            length = struct.unpack(">H", self.rfile.read(2))[0]
        mask = self.rfile.read(4)
        return bytes(b ^ mask[i % 4] for i, b in enumerate(self.rfile.read(length)))

    def obey(self, order):
        k = kept()
        k["told"].append(order)
        if order["cmd"] == "config":
            new = dict(order["config"])
            k["group"].update(new.pop("groups", {}).get("", {}))
            k["config"].update(new)
        elif order["cmd"] == "link":
            # A token that starts with "bad" is one their server doesn't know.
            if order["token"] and not order["token"].startswith("bad"):
                k["account"] = order["name"]
        elif order["cmd"] == "state":
            k["group"]["paused"] = order["state"] == "pause"
        with open(KEPT + ".new", "w") as f:
            json.dump(k, f)
        os.replace(KEPT + ".new", KEPT)

    def log_message(self, *args):
        pass


host, _, port = os.environ["FAKE_LISTEN"].partition(",")[0].rpartition(":")
ThreadingHTTPServer((host, int(port)), Handler).serve_forever()

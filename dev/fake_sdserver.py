#!/usr/bin/env python3
"""A stand-in for stable-diffusion.cpp's server, started by dev/podman with the container's mounts.

It checks that every model file it is told about is there, serves /v1/models,
/v1/images/generations and /v1/images/edits as the real one does, and answers with plain pictures
whose colour follows the seed.
"""
import base64
import email
import hashlib
import json
import os
import re
import struct
import time
import sys
import zlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

MOUNTS = json.loads(os.environ["FAKE_MOUNTS"])
ARGS = json.loads(os.environ.get("FAKE_ARGS") or "[]")


def host(path):
    """Where a path inside the container is on this machine."""
    for inside, outside in MOUNTS.items():
        if path == inside or path.startswith(inside + "/"):
            return outside + path[len(inside):]
    return "/nonexistent"


for flag in ("--diffusion-model", "--vae", "--llm"):
    path = ARGS[ARGS.index(flag) + 1]
    if not os.path.isfile(host(path)):
        raise SystemExit("no model file at " + path)


def png(width, height, seed):
    def part(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    colour = hashlib.sha256(str(seed).encode()).digest()[:3]
    rows = (b"\0" + colour * width) * height
    return (b"\x89PNG\r\n\x1a\n" + part(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 2, 0, 0, 0))
            + part(b"IDAT", zlib.compress(rows)) + part(b"IEND", b""))


def pictures(prompt, size, count, kind):
    extra = re.search(r"<sd_cpp_extra_args>(.*?)</sd_cpp_extra_args>", prompt)
    seed = json.loads(extra.group(1))["seed"] if extra else 42
    width, height = (int(x) for x in size.split("x"))
    # A PNG whatever was asked for: the real one encodes the others.
    data = [{"b64_json": base64.b64encode(png(width, height, seed + n)).decode()} for n in range(count)]
    return {"created": 0, "output_format": kind, "data": data}


class Handler(BaseHTTPRequestHandler):
    def send(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/v1/models":
            return self.send(200, {"data": [{"id": "sd-cpp-local", "object": "model"}]})
        self.send(404, {"error": "no such page"})

    def do_POST(self):
        body = self.rfile.read(int(self.headers.get("content-length") or 0))
        time.sleep(float(os.environ.get("FAKE_PICTURE_S", "0")))  # as if it took a while
        if self.path == "/v1/images/generations":
            r = json.loads(body)
            return self.send(200, pictures(r["prompt"], r["size"], r["n"], r["output_format"]))
        if self.path == "/v1/images/edits":
            form = email.message_from_bytes(b"content-type: " + self.headers["content-type"].encode() + b"\r\n\r\n" + body)
            fields, images = {}, []
            for p in form.get_payload():
                name = p.get_param("name", header="content-disposition")
                if name == "image[]":
                    images.append(p.get_payload(decode=True))
                else:
                    fields[name] = p.get_payload(decode=True).decode()
            if not images:
                return self.send(400, {"error": "image[] is required"})
            return self.send(200, pictures(fields["prompt"], fields["size"], int(fields["n"]), fields["output_format"]))
        self.send(404, {"error": "no such page"})


address, _, port = os.environ["FAKE_LISTEN"].split(",")[0].rpartition(":")
print("listening on", port, file=sys.stderr)
ThreadingHTTPServer((address, int(port)), Handler).serve_forever()

#!/usr/bin/env python3
"""Stands for halOS Nexus in the update test, for a machine on a network without internet. It passes
halOS's images on from the test's registry, and engine files from a folder, over TLS, and only to the
machine whose certificate it is given, as Nexus does (src/mirror.rs in halOS-nexus).

Usage: nexus.py <port> <folder with nexus.crt, nexus.key and machine.crt> <folder of engine files>
       nexus.py link <port> <the same folder>    writes link.json, as the machine keeps it once paired
"""
import hashlib
import http.server
import json
import os
import ssl
import subprocess
import sys
import urllib.error
import urllib.request

REGISTRY = "http://127.0.0.1:5000"


def der(*args):
    return subprocess.run(["openssl", *args, "-outform", "DER"], capture_output=True, check=True).stdout


def link(port, folder):
    at = lambda name: os.path.join(folder, name)
    for who in ("nexus", "machine"):
        subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "2", "-subj", "/CN=halos-link", "-addext", "subjectAltName=DNS:halos-link", "-keyout", at(who + ".key"), "-out", at(who + ".crt")], capture_output=True, check=True)
    key = der("pkcs8", "-topk8", "-nocrypt", "-in", at("machine.key"))
    kept = {
        "on": True,
        "identity": {"cert": list(der("x509", "-in", at("machine.crt"))), "key": list(key)},
        "lead": {"cert": hashlib.sha256(der("x509", "-in", at("nexus.crt"))).hexdigest(), "name": "test", "address": "10.0.2.2", "nexus": True, "closed": port},
    }
    with open(at("link.json"), "w") as f:
        json.dump(kept, f)


def serve(port, folder, engines):
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            self.answer(True)

        def do_HEAD(self):
            self.answer(False)

        def answer(self, body):
            path = self.path
            if path == "/v2/":
                return self.reply(200, {}, b"", body)
            if path.startswith("/engines/") and ".." not in path:
                try:
                    with open(os.path.join(engines, path[len("/engines/"):]), "rb") as f:
                        return self.reply(200, {}, f.read(), body)
                except OSError:
                    return self.reply(404, {}, b"", body)
            if not path.startswith("/v2/ghcr.io/n4berius/"):
                return self.reply(404, {}, b"", body)
            ask = urllib.request.Request(REGISTRY + "/v2/" + path[len("/v2/ghcr.io/n4berius/"):], method=self.command)
            ask.add_header("Accept", ", ".join(self.headers.get_all("Accept") or ["*/*"]))
            try:
                with urllib.request.urlopen(ask) as r:
                    self.send_response(r.status)
                    for name in ("Content-Type", "Content-Length", "Docker-Content-Digest"):
                        if r.headers[name]:
                            self.send_header(name, r.headers[name])
                    self.end_headers()
                    while body and (piece := r.read(1 << 20)):
                        self.wfile.write(piece)
            except urllib.error.HTTPError as e:
                self.reply(e.code, {}, b"", body)

        def reply(self, status, headers, data, body):
            self.send_response(status)
            for name, value in headers.items():
                self.send_header(name, value)
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            if body:
                self.wfile.write(data)

    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Handler)
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(os.path.join(folder, "nexus.crt"), os.path.join(folder, "nexus.key"))
    tls.load_verify_locations(os.path.join(folder, "machine.crt"))
    tls.verify_mode = ssl.CERT_REQUIRED
    server.socket = tls.wrap_socket(server.socket, server_side=True)
    server.serve_forever()


if sys.argv[1] == "link":
    link(int(sys.argv[2]), sys.argv[3])
else:
    serve(int(sys.argv[1]), sys.argv[2], sys.argv[3])

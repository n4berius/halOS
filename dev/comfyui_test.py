#!/usr/bin/env python3
"""Tries ComfyUI on stand-ins: download, start, the gate in front of it (only admins, without
halOS's cookie, only its own page changes something, websockets), custom nodes, outputs going to
Artifacts, stopping the chat model for it, and uninstalling."""
import base64
import http.client
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
WEB, GATE, HF = 8079, 8089, 18090
PASSWORD = "correct horse battery"


def request(port, method, path, body=None, headers=None, cookie=None):
    c = http.client.HTTPConnection("127.0.0.1", port, timeout=20)
    h = dict(headers or {})
    if body is not None:
        h["content-type"] = "application/json"
        body = json.dumps(body)
    if cookie:
        h["cookie"] = cookie
    c.request(method, path, body, h)
    r = c.getresponse()
    data = r.read()
    c.close()
    return r.status, dict((k.lower(), v) for k, v in r.getheaders()), data


def api(method, path, body=None, cookie=None, want=200):
    status, headers, data = request(WEB, method, "/api" + path, body, {"x-halos": "1"}, cookie)
    assert status == want, (method, path, status, data)
    return json.loads(data or b"{}"), headers


def until(what, check, seconds=60):
    end = time.time() + seconds
    while time.time() < end:
        v = check()
        if v:
            return v
        time.sleep(0.5)
    raise AssertionError("waited for " + what)


def main():
    state = tempfile.mkdtemp(prefix="halos-comfy-")
    env = dict(os.environ, HALOS_LISTEN=f"127.0.0.1:{WEB}", HALOS_LISTEN_COMFY=f"127.0.0.1:{GATE}",
               HALOS_DEV_DIR=state, FAKE_HF_PORT=str(HF), FAKE_PULL_S="1", FAKE_LOAD_S="1")
    run = subprocess.Popen([os.path.join(ROOT, "dev/run.sh")], env=env, stdout=subprocess.PIPE, text=True,
                           start_new_session=True)
    try:
        for line in run.stdout:
            if "ready at" in line:
                break
        else:
            raise AssertionError("halOS didn't start")
        check(state)
        print("All good.")
    finally:
        os.killpg(run.pid, signal.SIGTERM)
        run.wait(30)
        shutil.rmtree(state, ignore_errors=True)


def check(state):
    _, h = api("POST", "/setup", {"password": PASSWORD})
    admin = h["set-cookie"].split(";")[0]
    assert api("GET", "/overview", cookie=admin)[0]["comfyui"] is True

    api("POST", "/users", {"name": "sam", "password": PASSWORD + "!", "role": "user"}, admin)
    _, h = api("POST", "/login", {"name": "sam", "password": PASSWORD + "!"})
    sam = h["set-cookie"].split(";")[0]
    api("GET", "/comfyui", cookie=sam, want=403)
    assert api("GET", "/overview", cookie=sam)[0]["comfyui"] is False

    c = api("GET", "/comfyui", cookie=admin)[0]
    assert not c["installed"] and c["state"] == "off", c
    api("POST", "/comfyui/start", {}, admin, want=409)
    api("POST", "/comfyui/install", {"agreed": False}, admin, want=400)
    api("POST", "/comfyui/install", {"agreed": True}, admin)
    until("the download", lambda: api("GET", "/comfyui", cookie=admin)[0]["installed"])

    api("POST", "/comfyui/start", {}, admin)
    until("ComfyUI", lambda: api("GET", "/comfyui", cookie=admin)[0]["state"] == "ready")

    # The gate: admins only.
    for cookie in (None, sam, "halos_session=made-up"):
        status, _, data = request(GATE, "GET", "/", cookie=cookie)
        assert status == 401 and b"Sign in to halOS" in data, (cookie, status, data)
    status, headers, data = request(GATE, "GET", "/echo", cookie=admin, headers={"authorization": "Bearer k"})
    assert status == 200, (status, data)
    seen = json.loads(data)["headers"]
    assert not {"cookie", "authorization", "x-api-key"} & set(seen), seen
    assert "set-cookie" not in headers, headers
    here = f"127.0.0.1:{GATE}"
    assert request(GATE, "POST", "/echo", {}, {"origin": f"http://{here}"}, admin)[0] == 200
    for other in (f"http://127.0.0.1:{WEB}", "https://example.org", "null"):
        assert request(GATE, "POST", "/echo", {}, {"origin": other}, admin)[0] == 403, other
    websocket(admin, f"http://{here}", 101)
    websocket(admin, "https://example.org", 403)
    websocket(None, f"http://{here}", 401)

    # What it makes is kept for the admin, and a link in its folder is not followed.
    data_dir = os.path.join(state, "models", "_comfyui")
    secret = os.path.join(state, "secret.png")
    with open(secret, "w") as f:
        f.write("not yours")
    made = os.path.join(data_dir, "output", "made.png")
    os.symlink(secret, os.path.join(data_dir, "output", "link.png"))
    with open(made, "wb") as f:
        f.write(b"\x89PNG made by ComfyUI")
    os.utime(made, (time.time() - 60,) * 2)
    os.utime(secret, (time.time() - 60,) * 2)
    kept = until("the picture in Artifacts", lambda: api("GET", "/artifacts", cookie=admin)[0]["items"], 30)
    assert [(a["title"], a["kind"], a["owner"]) for a in kept] == [("made.png", "picture", "halos_admin")], kept

    # Custom nodes: listed, removed only while stopped, and never outside their folder.
    nodes = os.path.join(data_dir, "custom_nodes")
    os.mkdir(os.path.join(nodes, "A-node"))
    os.symlink(state, os.path.join(nodes, "a-link"))
    assert [n["name"] for n in api("GET", "/comfyui", cookie=admin)[0]["nodes"]] == ["A-node"]
    api("DELETE", "/comfyui/nodes/A-node", cookie=admin, want=409)
    api("GET", "/engines/comfyui/uninstall", cookie=admin)
    assert api("GET", "/engines/comfyui/uninstall", cookie=admin)[0]["blocked"]
    api("POST", "/comfyui/stop", {}, admin)
    assert api("GET", "/comfyui", cookie=admin)[0]["state"] == "off"
    assert request(GATE, "GET", "/", cookie=admin)[0] == 502
    api("DELETE", "/comfyui/nodes/..", cookie=admin, want=404)
    api("DELETE", "/comfyui/nodes/a-link", cookie=admin)
    assert os.path.exists(secret), "removing a link removed what it points to"
    api("DELETE", "/comfyui/nodes/A-node", cookie=admin)
    assert not api("GET", "/comfyui", cookie=admin)[0]["nodes"]

    api("POST", "/comfyui/start", {"safe": True}, admin)
    c = api("GET", "/comfyui", cookie=admin)[0]
    assert c["safe"], c
    api("POST", "/comfyui/stop", {}, admin)

    # An update of halOS names a newer image: Start downloads it instead of starting the old one.
    listed = os.path.join(state, "podman", "images.json")
    with open(listed) as f:
        images = json.load(f)
    [ref] = [r for r in images if "halos-comfyui" in r]
    old = ref.partition("@")[0] + "@sha256:" + "1" * 64
    images[old] = dict(images.pop(ref), Ref=old, Digest=old.partition("@")[2])
    with open(listed, "w") as f:
        json.dump(images, f)
    said = api("POST", "/comfyui/start", {}, admin, want=409)[0]
    assert "newer ComfyUI" in json.dumps(said), said
    until("the newer download", lambda: not api("GET", "/comfyui", cookie=admin)[0]["installing"])
    api("POST", "/comfyui/start", {}, admin)
    api("POST", "/comfyui/stop", {}, admin)

    freed = api("POST", "/engines/comfyui/uninstall", {}, admin)[0]
    assert "freed" in freed
    assert not api("GET", "/comfyui", cookie=admin)[0]["installed"]
    assert os.path.isdir(os.path.join(data_dir, "user")), "its files should stay"


def websocket(cookie, origin, want):
    key = base64.b64encode(os.urandom(16)).decode()
    lines = ["GET /ws HTTP/1.1", f"Host: 127.0.0.1:{GATE}", "Upgrade: websocket", "Connection: Upgrade",
             "Sec-WebSocket-Version: 13", f"Sec-WebSocket-Key: {key}", f"Origin: {origin}"]
    if cookie:
        lines.append(f"Cookie: {cookie}")
    with socket.create_connection(("127.0.0.1", GATE), timeout=10) as s:
        s.sendall(("\r\n".join(lines) + "\r\n\r\n").encode())
        got = b""
        while b"\r\n\r\n" not in got:
            got += s.recv(4096)
        assert got.split()[1] == str(want).encode(), got
        if want == 101:
            s.sendall(b"hello")
            after = got.split(b"\r\n\r\n", 1)[1]
            while len(after) < 5:
                after += s.recv(4096)
            assert after == b"hello", after


if __name__ == "__main__":
    sys.exit(main())

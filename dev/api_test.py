#!/usr/bin/env python3
"""Walks the first-preview path through halosd's HTTP API, without a browser.

  dev/api_test.py                     starts dev/run.sh on free ports, tests, stops it
  dev/api_test.py --more              also: gated and unusable repositories, a dropped connection, a small machine's limits
  dev/api_test.py --base http://127.0.0.1:8080 --hf http://127.0.0.1:18090
                                      tests a fresh halOS that already runs (no password set yet)
  --model ID                          the recommended model to download (default: the smallest Halogen one that fits, which the stand-in has)

It stops at the first failure, and exits 0 only when every step passed.
"""
import argparse
import base64
import http.client
import http.cookiejar
import json
import os
import re
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

HERE = os.path.dirname(os.path.realpath(__file__))
PASSWORD = "correct horse battery"


class Client:
    """One person's browser: keeps its own cookies. key= sends an API key and no cookie."""

    def __init__(self, base):
        self.base = base
        # halosd changes something for a signed-in browser only with this header, which its page sends.
        self.own = {"X-Halos": "1"}
        self.open = urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar())).open

    def raw(self, method, path, body=None, headers=None, timeout=60):
        data = body if body is None or isinstance(body, bytes) else json.dumps(body).encode()
        r = urllib.request.Request(self.base + path, data, {**self.own, **({"Content-Type": "application/json"} if data else {}), **(headers or {})}, method=method)
        try:
            return self.open(r, timeout=timeout)
        except urllib.error.HTTPError as e:
            return e

    def api(self, method, path, body=None, expect=200):
        r = self.raw(method, "/api" + path, body)
        text = r.read().decode()
        ok = r.status // 100 == 2 if expect == 200 else r.status in (expect if isinstance(expect, tuple) else (expect,))
        check(ok, f"{method} /api{path} answered {r.status}, expected {expect}: {text[:400]}")
        try:
            d = json.loads(text or "{}")
        except ValueError:
            check(False, f"{method} /api{path} did not answer JSON: {text[:200]}")
        if r.status >= 400:
            check(isinstance(d.get("error"), str) and d["error"], f"{method} /api{path}: an error needs {{error: sentence}}, got {text[:200]}")
        return d


class Failed(Exception):
    pass


def check(ok, message):
    if not ok:
        raise Failed(message)


def wait(what, test, seconds=60, every=0.25):
    end, last = time.time() + seconds, None
    while time.time() < end:
        last = test()
        if last:
            return last
        time.sleep(every)
    raise Failed(f"waited {seconds} s for {what}")


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


# While this file exists, the engine's stand-in is slower and answers wrongly.
WORSE = os.path.join(tempfile.gettempdir(), f"halos-worse-{os.getpid()}")


class Run:
    """dev/run.sh on free ports, with its output kept for when something fails."""

    def __init__(self, **env):
        port, hf = free_port(), free_port()
        self.base, self.hf, self.lines = f"http://127.0.0.1:{port}", f"http://127.0.0.1:{hf}", []
        defaults = {"FAKE_LOAD_S": "3", "FAKE_PULL_S": "2", "FAKE_WORSE": WORSE}
        self.p = subprocess.Popen([os.path.join(HERE, "run.sh")], env={**defaults, **os.environ, "HALOS_LISTEN": f"127.0.0.1:{port}", "FAKE_HF_PORT": str(hf), **env}, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
        self.ready = threading.Event()
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        for line in self.p.stdout:
            self.lines.append(line)
            if "run.sh: ready at " in line:
                self.ready.set()

    def start(self):
        while not self.ready.wait(0.2):
            if self.p.poll() is not None:
                time.sleep(0.2)
                raise Failed("run.sh stopped:\n" + "".join(self.lines[-40:]))

    def stop(self):
        if self.p.poll() is None:
            self.p.send_signal(signal.SIGTERM)
            try:
                self.p.wait(30)
            except subprocess.TimeoutExpired:
                self.p.kill()


step_no = 0


def step(name):
    global step_no
    step_no += 1
    print(f"{step_no:3}. {name}", flush=True)


def picture_form(fields, picture):
    """A form that asks for a changed picture, and its Content-Type."""
    edge = "halos-test"
    parts = [f'--{edge}\r\nContent-Disposition: form-data; name="{k}"\r\n\r\n{v}\r\n'.encode() for k, v in fields.items()]
    parts.append(f'--{edge}\r\nContent-Disposition: form-data; name="image[]"; filename="a.png"\r\n\r\n'.encode() + picture + b"\r\n")
    return b"".join(parts) + f"--{edge}--\r\n".encode(), "multipart/form-data; boundary=" + edge


def stream(c, body, headers=None):
    """A streamed chat: (pieces of the answer, pieces of the thinking, seconds from first to last piece)."""
    r = c.raw("POST", "/v1/chat/completions", {**body, "stream": True}, headers)
    if r.status != 200:  # not check(): its message would read the stream before the test does
        raise Failed(f"chat answered {r.status}: {r.read()[:300]}")
    check("text/event-stream" in r.headers.get("Content-Type", ""), "a streamed chat needs Content-Type text/event-stream")
    text, thinking, first, last, done = [], [], None, None, False
    for line in r:
        line = line.decode().strip()
        if not line.startswith("data:"):
            continue
        if line == "data: [DONE]":
            done = True
            break
        d = json.loads(line[5:])
        delta = (d.get("choices") or [{}])[0].get("delta", {})
        for k, to in (("content", text), ("reasoning_content", thinking)):
            if delta.get(k):
                to.append(delta[k])
                last = time.time()
                first = first or last
    check(done, "the stream ended without [DONE]")
    return text, thinking, (last or 0) - (first or 0)


def send(base, method, path, body, headers, length=None):
    """Sends a request on a connection of its own and doesn't read the answer. Whoever closes the socket has left."""
    host, port = base.split("//")[1].split(":")
    data = b"" if body is None else json.dumps(body).encode()
    head = {"Host": f"{host}:{port}", "Content-Type": "application/json", "Content-Length": len(data) if length is None else length, **headers}
    s = socket.create_connection((host, int(port)), timeout=30)
    s.sendall(f"{method} {path} HTTP/1.1\r\n".encode() + "".join(f"{k}: {v}\r\n" for k, v in head.items()).encode() + b"\r\n" + data)
    return s

# Who each address under /api is for, as main.rs's routes() lists them. A new one belongs here too:
# the test fails until it is.
ROUTES = {
    "anyone": """
    GET /session, GET /glance, POST /setup, POST /login, POST /logout, POST /unlock, POST /login/passkey, POST /login/passkey/finish, POST /network/keep/{code}, POST /invite, POST /invite/accept
    """,
    "someone": """
    GET /endpoints, GET /making, GET /making/{id}, DELETE /making/{id}, GET /apps, POST /apps/code, PUT /apps/{id}, DELETE /apps/{id},
    POST /me/password, GET /me/factors, POST /me/passkeys, POST /me/passkeys/finish, POST /me/passkeys/{id}/remove, POST /me/totp,
    POST /me/totp/finish, POST /me/totp/remove, GET /usage/me, GET /made/me, GET /money, PUT /money, POST /usage/ask, GET /limits, GET /keys, POST /keys, DELETE /keys/{id}, GET /chats, DELETE /chats, GET /chats/{id},
    PUT /chats/{id}, DELETE /chats/{id}, GET /projects, GET /projects/{id}, PUT /projects/{id}, DELETE /projects/{id}, GET /voices, POST /voices, DELETE /voices/{id}, GET /voices/{id}/sound, GET /overview, GET /audio, GET /audio/progress, GET /images,
    GET /artifacts, POST /artifacts, DELETE /artifacts/{id}, GET /artifacts/{id}/file,
    GET /memories, POST /memories, DELETE /memories, GET /memories/download, PUT /memories/{id}, DELETE /memories/{id}, GET /websearch, GET /docs
    """,
    "admin": """
    GET /glance/show, PUT /glance/show, DELETE /users/{name}/factors, GET /usage, GET /made, POST /usage/answer, PUT /limits, GET /costs, PUT /costs, POST /costs/prices, GET /users, POST /users, PUT /users/{name}, GET /invites, POST /invites, DELETE /invites/{id},
    DELETE /users/{name}, PUT /keys/{id}, GET /memory-room, PUT /memory-room, GET /settings, PUT /settings, GET /recovery-key, POST /recovery-key, POST /backup, GET /backup/auto,
    PUT /backup/auto, DELETE /backup/auto, POST /backup/auto/run, POST /backup/restore, GET /https, PUT /https, DELETE /https, GET /mail, PUT /mail,
    DELETE /mail, POST /mail/test, GET /phone, PUT /phone, DELETE /phone, POST /phone/test, GET /webhook, PUT /webhook, DELETE /webhook, POST /webhook/test, GET /network, PUT /network, PUT /network/name, GET /proxy, PUT /proxy, POST /network/bond, POST /network/split, POST /network/undo, GET /ssh, PUT /ssh, GET /live, GET /live/disks, POST /live/begin, GET /system,
    POST /system/power, GET /system/drives, POST /system/drives, GET /power, PUT /power, GET /sleep, PUT /sleep, GET /switching, PUT /switching, GET /second, PUT /second, GET /iommu, PUT /iommu, GET /updates, POST /updates/check,
    PUT /updates/patches, POST /update-check, POST /updates/{id}/install, POST /updates/{id}/back, POST /updates/{id}/cancel, POST /alerts/{id}/dismiss, GET /metrics,
    DELETE /audio/{id}, POST /audio/{id}/download, GET /comfyui, PUT /comfyui, POST /comfyui/install, POST /comfyui/start, POST /comfyui/stop, DELETE /comfyui/nodes/{name}, DELETE /images/{id}, POST /images/{id}/download, GET /speed, POST /speed, DELETE /speed, GET /bench, POST /bench, DELETE /bench/{id}, POST /bench/{id}/{action}, GET /self-test, POST /self-test, GET /tune, POST /tune, DELETE /tune, POST /tune/stop, POST /tune/undo, GET /logs, GET /logs/report, DELETE /logs, POST /jobs/{id}/{action}, DELETE /jobs/{id}, GET /models, GET /models/from, PUT /models/from, POST /models/accept, GET /models/terms, GET /models/search,
    GET /models/makers, GET /models/popular, GET /models/repo, POST /models/download, POST /models/check, DELETE /models/{id}, POST /models/{id}/update,
    POST /models/{id}/back, DELETE /models/{id}/previous, GET /shares, PUT /shares, DELETE /shares/{id}, GET /shares/{id}/models,
    GET /adapters, POST /adapters, GET /adapters/search, GET /adapters/repo, PUT /adapters/{id}, DELETE /adapters/{id}, GET /shares/{id}/adapters, POST /shares/{id}/adapters,
    POST /tour/done, POST /shares/{id}/copy, POST /shares/{id}/send, POST /shares/{id}/send/check, GET /usb, POST /usb/{id}/{action}, GET /engines/{id}, POST /engines/{id}/estimate, PUT /engines/{id}/config, POST /engines/{id}/use, GET /engines/{id}/logs,
    GET /engines/{id}/command, POST /engines/{id}/go-back, POST /engines/{id}/{action}, POST /engines/{id}/install, DELETE /engines/{id}/install,
    PUT /websearch, POST /websearch/try, PUT /docs, POST /docs/libraries, DELETE /docs/libraries/{id}, POST /docs/check, DELETE /docs/failed, POST /docs/asked/{id}, GET /folding, PUT /folding, POST /folding/pause, PUT /folding/link, GET /agentworld, PUT /agentworld, POST /agentworld/pause, GET /engines/{id}/uninstall, POST /engines/{id}/uninstall, GET /pool, PUT /pool, POST /pool/join, DELETE /pool/join, POST /pool/leave, POST /pool/allow, PUT /pool/workers/{id},
    POST /pool/workers, DELETE /pool/workers/{id}, POST /engines/{id}/saves, DELETE /engines/{id}/saves/{save}, POST /failed-start/dismiss, POST /failed-start/retry
    """,
}


def routes():
    """(method, path, who) for every route, with a name in place of each {part}."""
    return [(*r.split(), who) for who, text in ROUTES.items() for r in text.replace("\n", " ").split(",") if r.strip()]


def routes_of_halosd():
    """The same from halosd's source: {"GET /session", ...}."""
    with open(os.path.join(HERE, "..", "crates", "halosd", "src", "main.rs")) as f:
        text = f.read()
    text = text[text.index("fn routes("):text.index("from_fn(same_page)")]
    found = set()
    for part in re.split(r"\.route\(\s*", text)[1:]:
        path = re.match(r'"([^"]+)"', part).group(1)
        found |= {f"{m.upper()} {path}" for m in re.findall(r"\b(get|post|put|delete)\(", part)}
    return found


class Test:
    def __init__(self, base, hf, model):
        self.base, self.hf, self.want = base, hf, model
        self.admin = Client(base)
        self.site = Client(hf) if hf else None

    def fake(self, **settings):
        """Changes and reads the Hugging Face stand-in's settings and counters."""
        if not self.site:
            return None
        r = self.site.raw("POST", "/_fake", settings) if settings else self.site.raw("GET", "/_fake")
        return json.loads(r.read())

    def job(self, id_):
        o = self.admin.api("GET", "/overview")
        return next((j for j in o["jobs"] if j["id"] == id_), None) or check(False, f"job {id_} is not in the overview")

    def engine(self):
        return self.admin.api("GET", "/overview")["engines"][0]

    def running(self, seconds=90, after=None):
        """Waits until the engine runs (since a time after `after`), and returns the states seen."""
        seen = []

        def test():
            e = self.engine()
            if not seen or seen[-1] != e["state"]:
                seen.append(e["state"])
            check(e["state"] != "failed", "the engine failed: " + e["message"])
            return e["state"] == "running" and (after is None or (e["since"] or 0) >= after)
        wait("the engine to run", test, seconds)
        return seen

    def finish(self, id_, seconds=180):
        def test():
            j = self.job(id_)
            check(j["state"] not in ("failed", "cancelled"), f"the download ended as {j['state']}: {j['message']}")
            return j["state"] == "done" and j
        return wait("the download to finish", test, seconds)

    def setup(self):
        a = self.admin
        step("First run: set the halos_admin password")
        s = a.api("GET", "/session")
        check(s["state"] == "setup", f"a fresh halOS must be in state setup, this one is {s['state']}")
        a.api("GET", "/overview", expect=401)
        a.api("POST", "/setup", {"password": "short"}, expect=(400, 422))
        s = a.api("POST", "/setup", {"password": PASSWORD})
        check(s["state"] == "ready" and s["user"] == {"name": "halos_admin", "role": "admin"}, f"setup answered {s}")
        check(a.api("GET", "/session")["state"] == "ready", "the cookie from setup does not sign in")
        Client(self.base).api("POST", "/setup", {"password": "another password"}, expect=(400, 401, 403, 404, 409))
        step("A browser always gets the page of this version")
        old = {"If-None-Match": '"0.00000000-251"', "If-Modified-Since": "Fri, 01 Jan 2100 00:00:00 GMT"}
        for path in ("/", "/index.html", "/anything"):
            r = a.raw("GET", path, headers=old)
            check(r.status == 200 and r.headers["Cache-Control"] == "no-cache" and not r.headers["ETag"] and not r.headers["Last-Modified"], f"{path}: {r.status} {r.headers}")
        r = a.raw("GET", "/assets/index-ofanotherversion.js")
        check(r.status == 404 and r.headers["Cache-Control"] == "no-cache", f"a file that isn't here: {r.status} {r.headers}")
        step("Overview and system")
        e = self.engine()
        check(e["state"] == "not_set_up" and e["model"] is None, f"the engine starts as {e['state']}")
        y = a.api("GET", "/system")
        check(y["memory_gib"] in (64, 128, 192) and y["disk"]["free"] > 0, f"system: {y}")

    def download(self):
        a = self.admin
        step("Recommended models")
        m = a.api("GET", "/models")
        check(m["recommended"], "nothing is recommended")
        check(sum(x["best"] for x in m["recommended"]) == 1, "one model should be the best match")
        for x in m["recommended"]:
            seg = sum(s["gib"] for s in x["estimate"]["segments"])
            check(abs(seg - x["estimate"]["total_gib"]) < 1 or x["estimate"]["verdict"] == "too_big", f"{x['id']}: the memory segments add up to {seg}, not {x['estimate']['total_gib']}")
        fits = [x for x in m["recommended"] if x["estimate"]["verdict"] != "too_big" and x["format"] == "native" and x["engine"] == "halogen"]
        pick = next((x for x in m["recommended"] if x["id"] == self.want), None) if self.want else min(fits, key=lambda x: x["download"], default=None)
        check(pick, f"no model to test with; recommended: {[x['id'] for x in m['recommended']]}")
        step(f"Download {pick['name']}")
        self.fake(rate=6_000_000)
        before = self.fake()
        job = a.api("POST", "/models/download", {"catalog": pick["id"]})["job"]
        j = wait("progress", lambda: (x := self.job(job))["state"] == "running" and x["done"] > 0 and x["rate"] > 0 and x["total"] > x["done"] and x, 30)
        check(next(x for x in a.api("GET", "/models")["recommended"] if x["id"] == pick["id"])["state"] == "downloading", "the catalog does not say downloading")
        step("Pause it")
        a.api("POST", f"/jobs/{job}/pause")
        wait("the pause", lambda: self.job(job)["state"] == "paused", 10)
        # What was on its way when it paused may still arrive. After that nothing may, for a second and a half.
        def still():
            d1 = self.job(job)["done"]
            time.sleep(1.5)
            p = self.job(job)
            return p["done"] == d1 and p["rate"] == 0 and p
        p = wait("a paused download to stand still", still, 15, every=0)
        check(p["done"] >= j["done"] * 0.5, f"pausing lost what was already here: {j['done']} before, {p['done']} after")
        step("Resume it, to the end")
        self.fake(rate=0)
        a.api("POST", f"/jobs/{job}/resume")
        done = self.finish(job)
        check(done["done"] == done["total"] > 0, f"done {done['done']} of {done['total']}")
        if before:
            after = self.fake()
            check(after["stats"]["resumed"] > before["stats"]["resumed"], "no request with a Range came after the pause: it started again from zero")
        m = a.api("GET", "/models")
        self.model = next((x for x in m["installed"] if x["id"] == done.get("model")), None)
        check(self.model, f"job.model is {done.get('model')!r}, which is not among the installed: {[x['id'] for x in m['installed']]}")
        check(self.model["engine"] == "halogen" and self.model["size"] > 0 and not self.model["in_use"], f"installed: {self.model}")
        check(m["disk"]["models"] > 0, "disk.models is 0")

    def second_drive(self):
        """Adds the pretend second drive, before anything is downloaded."""
        a = self.admin
        step("A second drive for models: it takes the password, and then new models go there")
        d = a.api("GET", "/system/drives")
        check(d["drives"] == [] and len(d["spare"]) == 1, f"drives: {d}")
        disk = d["spare"][0]["name"]
        a.api("POST", "/system/drives", {"disk": disk, "password": ""}, expect=400)
        a.api("POST", "/system/drives", {"disk": disk, "password": "not the password"}, expect=403)
        a.api("POST", "/system/drives", {"disk": "sda", "password": PASSWORD}, expect=400)
        d = a.api("POST", "/system/drives", {"disk": disk, "password": PASSWORD})
        check(len(d["drives"]) == 1 and d["spare"] == [], f"drives after adding: {d}")

    def on_the_second_drive(self):
        a = self.admin
        step("The model is on the second drive")
        d = a.api("GET", "/system/drives")["drives"][0]
        check(d["models"] > 0, f"nothing is on the second drive: {d}")
        check(self.model["size"] > 0, f"installed: {self.model}")

    def use(self):
        a = self.admin
        step("Use it, and wait until it runs")
        a.api("POST", "/engines/halogen/use", {"model": self.model["id"]})
        seen = self.running()
        print("     states: " + ", ".join(seen))
        check("starting" in seen, f"never saw it starting: {seen}")
        e = self.engine()
        check(e["model"]["id"] == self.model["id"] and e["model_name"] and e["context"] >= 8192, f"engine: {e}")
        self.name = e["model_name"]
        check(next(x for x in a.api("GET", "/models")["installed"] if x["id"] == self.model["id"])["in_use"], "the model is not marked in use")

    def chat(self):
        step("Chat, streamed, with the session cookie")
        text, _, spread = stream(self.admin, {"model": self.name, "messages": [{"role": "user", "content": "Hello there"}]})
        check(len(text) > 10 and spread > 0.2, f"the answer came in {len(text)} pieces over {spread:.2f} s: it is not streamed through")
        check(self.name in "".join(text), f"the answer does not name {self.name}: {''.join(text)[:200]}")
        step("Metrics move")
        n = wait("a reading", lambda: self.admin.api("GET", "/overview")["now"], 15)
        check(n["memory_used"] is None or n["memory_used"] > 0, f"now: {n}")
        own = self.admin.api("GET", "/overview")["own"]
        check(own and 1e6 < own[0]["memory"] < 500e6 and 0 <= own[0]["cpu"] <= 100, f"what halOS uses: {own}")
        parts = {s["name"]: s["gib"] for s in self.admin.api("GET", "/engines/halogen")["estimate"]["segments"]}
        check(0 < parts["halOS"] < 0.5 and "System reserve" in parts, f"the memory bar: {parts}")
        step("Speed test")
        # The last reading may still count the chat before.
        wait("the test to start", lambda: self.admin.raw("POST", "/api/speed", {}).status == 200, 20)
        self.admin.api("POST", "/speed", {}, expect=409)
        s = wait("its result", lambda: (lambda s: s["step"] is None and s)(self.admin.api("GET", "/speed")), 90)
        check(not s["error"] and len(s["results"]) == 1, f"speed: {s}")
        r = s["results"][0]
        check(r["read_tps"] > 0 and r["write_tps"] > 0 and r["read_tokens"] > 1000 and not r["timed"], f"speed: {r}")
        check(len(r["lengths"]) >= 1 and [n for n, _ in r["together"]] == [2, 4, 8], f"speed: {r}")

        step("Benchmarks")
        a = self.admin
        a.api("POST", "/bench", {"tests": []}, expect=400)
        a.api("POST", "/bench", {"tests": ["code", "bfcl"]})
        a.api("POST", "/bench", {"tests": ["code"]}, expect=409)
        a.api("POST", "/speed", {}, expect=409)
        first = a.api("GET", "/bench")["runs"][0]
        # Paused after some answers, it keeps them and goes on from there.
        wait("an answer to be scored", lambda: a.api("GET", "/bench")["runs"][0]["parts"][0]["done"] >= 10, 180)
        a.api("POST", f"/bench/{first['id']}/pause", {})
        paused = wait("it to pause", lambda: (lambda b: b["step"] is None and b["runs"][0])(a.api("GET", "/bench")), 90)
        kept = paused["parts"][0]["done"]
        check(paused["state"] == "paused" and 10 <= kept < 24, f"paused: {paused}")
        a.api("POST", f"/bench/{first['id']}/resume", {})
        done = wait("the run to end", lambda: (lambda b: b["step"] is None and b["runs"][0])(a.api("GET", "/bench")), 900)
        check(done["state"] == "done" and [p["done"] for p in done["parts"]] == [24, 24], f"done: {done}")
        check(all(0 < p["right"] < 24 for p in done["parts"]), f"scores: {done}")
        a.api("DELETE", f"/bench/{first['id']}")
        check(a.api("GET", "/bench")["runs"] == [], "the run stayed")

    def change(self):
        a = self.admin
        step("Change a setting and apply it")
        d = a.api("GET", "/engines/halogen")
        s = next((s for s in d["settings"] if s["key"] == "HALOGEN_KV_SLOTS"), None)
        check(s, f"no HALOGEN_KV_SLOTS among the settings: {[s['key'] for s in d['settings']]}")
        now = d["config"]["values"].get("HALOGEN_KV_SLOTS", s["default"])
        new = "2" if now != "2" else "4"
        config = {**d["config"], "values": {**d["config"]["values"], "HALOGEN_KV_SLOTS": new}}
        est = a.api("POST", "/engines/halogen/estimate", config)
        check(est["verdict"] in ("fits", "tight", "too_big") and est["segments"], f"estimate: {est}")
        t = int(time.time())
        r = a.api("PUT", "/engines/halogen/config", config)
        check(r.get("restarted") is True, f"the engine ran, so it must say restarted: {r}")
        self.running(after=t)
        command = a.api("GET", "/engines/halogen/command")["text"]
        check(re.search(r"HALOGEN_KV_SLOTS=['\"]?" + new, command), f"the container command lacks HALOGEN_KV_SLOTS={new}:\n{command}")
        text = "".join(stream(a, {"model": self.name, "messages": [{"role": "user", "content": "settings"}]})[0])
        check(f"HALOGEN_KV_SLOTS={new}" in text and f"{new} slots" in text, f"the engine did not start with {new} slots: {text[:600]}")
        check(a.api("GET", "/engines/halogen/logs?lines=50")["text"].strip(), "the engine log is empty")
        check(a.api("GET", "/logs")["size"] == "56 MB", "the logs' size")
        a.api("DELETE", "/logs")
        report = a.raw("GET", "/api/logs/report").read().decode()
        check("==== halOS" in report and "[address]" in report, f"the report: {report[:600]}")
        check("192.168.1.77" not in report and "hal_0123456789" not in report, f"the report gives away too much: {report[:900]}")
        for source, debug in (("halos", 0), ("engine", 1), ("audio", 1), ("images", 1), ("system", 0), ("kernel", 1), ("updates", 0)):
            logs = a.api("GET", f"/logs?source={source}&debug={debug}")
            check(source in [s["id"] for s in logs["sources"]], f"no {source} among the logs: {logs['sources']}")
            check("hal_0123456789" not in logs["text"], f"a key is in the {source} log: {logs['text'][:600]}")
        check("192.168.1.77" in a.api("GET", "/logs?source=halos")["text"], "the halOS log is empty")
        check(a.api("GET", "/logs?source=engine&debug=1")["text"].strip(), "the engine log is empty under Logs")
        check(self.engine()["state"] == "running", "the engine is not running after the restart")

    def cache(self):
        a = self.admin
        step("Keep conversations over a restart, then turn it off")
        d = a.api("GET", "/engines/halogen")["config"]
        used = lambda: a.api("GET", "/models")["disk"]["cache"]
        if self.model["id"] == "qwen3.8-27b":
            e = a.api("PUT", "/engines/halogen/config", {**d, "values": {"HALOGEN_CTX": "524288"}}, expect=400)["error"]
            check("at most 262144" in e, f"this model can't: {e}")
        for on in ("1", "0"):
            t = int(time.time())
            a.api("PUT", "/engines/halogen/config", {**d, "values": {**d["values"], "HALOGEN_CACHE_DIR": on, "HALOGEN_CACHE_DISK_GIB": "32"}})
            self.running(after=t)
            command = a.api("GET", "/engines/halogen/command")["text"]
            check((":/cache:rw" in command) == (on == "1") == ("HALOGEN_CACHE_DIR=/cache" in command.replace("'", "")), f"switch {on}:\n{command}")
            if on == "1":
                "".join(stream(a, {"model": self.name, "messages": [{"role": "user", "content": "Remember this"}]})[0])
                wait("something kept", used, 10)
        check(used() == 0, "turning it off should delete what was kept")

    def keys(self):
        a, nobody = self.admin, Client(self.base)
        ask = {"model": self.name, "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 20}
        code = lambda headers=None: nobody.raw("POST", "/v1/chat/completions", ask, headers).status
        step("API key: create it, use it, and be refused without it")
        r = a.api("POST", "/keys", {"name": "test app", "kind": "user"})
        secret, key = r["secret"], r["key"]
        check(secret.startswith("hal_") and len(secret) > 20 and secret not in json.dumps(a.api("GET", "/keys")), "the secret must start with hal_ and be shown once")
        bearer = {"Authorization": "Bearer " + secret}
        check((c := code()) == 401, f"without a key /v1 answered {c}, not 401")
        check((c := code({"Authorization": "Bearer hal_wrong"})) == 401, f"with a wrong key /v1 answered {c}, not 401")
        r = nobody.raw("POST", "/v1/chat/completions", ask, bearer)
        d = json.loads(r.read())
        check(r.status == 200 and d["choices"][0]["message"] and d["usage"]["completion_tokens"] == 20, f"with the key: {r.status} {d}")
        check((c := code({"x-api-key": secret})) == 200, f"with x-api-key: {c}")
        r = nobody.raw("GET", "/v1/models", headers=bearer)
        check(r.status == 200 and json.loads(r.read())["data"][0]["id"] == self.name, "/v1/models with the key")
        wait("the key's use to be counted", lambda: next(k for k in a.api("GET", "/keys") if k["id"] == key["id"])["tokens_month"] and True, 10)
        check(nobody.raw("GET", "/api/users", headers=bearer).status in (401, 403), "an API key must not open the admin API")
        step("Service token for metrics only")
        r = a.api("POST", "/keys", {"name": "prometheus", "kind": "service", "scope": "metrics"})
        m = nobody.raw("GET", "/metrics", headers={"Authorization": "Bearer " + r["secret"]})
        text = m.read().decode()
        check(m.status == 200 and re.search(r"^[a-z_:]+(\{.*\})? [0-9.eE+-]+$", text, re.M), f"/metrics: {m.status} {text[:200]}")
        check((c := code({"Authorization": "Bearer " + r["secret"]})) in (401, 403), f"a metrics token may not chat, got {c}")
        check(nobody.raw("GET", "/metrics").status in (401, 403), "/metrics must need a token")
        timed = re.search(r"^halos_time_to_first_token_seconds_count (\d+)$", text, re.M)
        check(timed and int(timed[1]) > 0, f"no streamed reply was timed: {text[:600]}")
        step("Revoke the key")
        a.api("DELETE", f"/keys/{key['id']}")
        check((c := code(bearer)) == 401, f"a revoked key answered {c}, not 401")

    def users(self):
        a = self.admin
        step("Add a user and sign in as them")
        a.api("POST", "/users", {"name": "sam", "password": "sams long password", "role": "user"})
        a.api("POST", "/users", {"name": "sam", "password": "sams long password", "role": "user"}, expect=(400, 409, 422))
        sam = Client(self.base)
        sam.api("POST", "/login", {"name": "sam", "password": "wrong password"}, expect=(400, 401, 403))
        s = sam.api("POST", "/login", {"name": "sam", "password": "sams long password"})
        check(s["user"] == {"name": "sam", "role": "user"}, f"login: {s}")
        o = sam.api("GET", "/overview")
        check(o["jobs"] == [] and o["alerts"] == [] and o["engines"], "a user sees engines, and no jobs or alerts")
        check(o["going"] == [] and o["folding"] is False and set(o["core"]) == {"model", "size"}, f"beside the chat: {o['going']}, {o['core']}")
        told, all_told = sam.api("GET", "/endpoints"), a.api("GET", "/endpoints")
        check(all(sorted(r) == ["by", "path", "state"] for r in told["rows"]), f"the list of addresses says more than it should: {told}")
        only_admin = [r for r in all_told["rows"] if r not in told["rows"]]
        check([r["path"] for r in only_admin] == ["/metrics"], f"an admin, and only an admin, sees the address for monitoring: {only_admin}")
        check({"path": "/v1/chat/completions", "state": "ready"}.items() <= told["rows"][0].items(), f"chat isn't ready: {told['rows'][0]}")
        for method, path in (("GET", "/engines/halogen"), ("GET", "/users"), ("GET", "/models"), ("GET", "/system"), ("POST", "/engines/halogen/stop")):
            sam.api(method, path, {} if method == "POST" else None, expect=403)
        sam.api("POST", "/keys", {"name": "x", "kind": "service", "scope": "all"}, expect=(400, 403))
        check(stream(sam, {"model": self.name, "messages": [{"role": "user", "content": "Hi"}]})[0], "a user can chat")
        secret = sam.api("POST", "/keys", {"name": "laptop", "kind": "user"})["secret"]
        check([k["name"] for k in sam.api("GET", "/keys")] == ["laptop"], "a user sees only their own keys")
        check(wait("their use", lambda: sam.api("GET", "/usage/me")["tokens_month"], 10) > 0, "usage")
        step("Token totals, and a key that expires")
        r = json.loads(sam.raw("POST", "/v1/chat/completions", {"model": self.name, "messages": [{"role": "user", "content": "Count me"}]}, headers={"Authorization": "Bearer " + secret}).read())["usage"]
        usage = lambda range_="all": a.api("GET", "/usage?range=" + range_)
        rows = lambda: {(x["kind"], x["name"]): x for x in usage()["rows"]}
        k = wait("the key's use", lambda: (x := rows()["key", "laptop"])["requests"] and x, 10)
        check((k["input"], k["output"], k["requests"], k["owner"]) == (r["prompt_tokens"], r["completion_tokens"], 1, "sam"), f"the key's row: {k}, the answer said {r}")
        u, t = rows()["user", "sam"], usage()["total"]
        check(u["requests"] == 2 and u["input"] > k["input"] and u["output"] > k["output"], f"a key counts for its owner too: {u}")
        check(usage("7d")["total"] == t, "everything was in the last 7 days")
        for f in ("input", "output", "requests"):
            check(sum(x[f] for x in usage()["rows"] if x["kind"] != "key") == t[f], f"people and service tokens should add up to the total of {f}: {usage()}")
        sam.api("GET", "/usage", expect=403)
        login = {x["name"]: x["last_login"] for x in a.api("GET", "/users")}
        check(all(x and abs(x - time.time()) < 600 for x in login.values()), f"last sign-ins: {login}")
        sam.api("POST", "/keys", {"name": "old", "kind": "user", "expires": int(time.time()) - 5}, expect=400)
        short = sam.api("POST", "/keys", {"name": "short", "kind": "user", "expires": int(time.time()) + 4})
        models = lambda s: Client(self.base).raw("GET", "/v1/models", headers={"Authorization": "Bearer " + s})
        check(short["key"]["expires"] and models(short["secret"]).status == 200, "it works until then")
        wait("the key to expire", lambda: models(short["secret"]).status == 401, 20)
        r = models(short["secret"])
        check(r.status == 401 and b"expired" in r.read() and models(secret).status == 200, "an expired key still works, or doesn't say why")
        check(next(x for x in sam.api("GET", "/keys") if x["name"] == "short")["last_used"], "the last use of a key that only listed the models")
        step("The most tokens a key and a person may use")
        def ask(who, s=None):
            r = who.raw("POST", "/v1/chat/completions", {"model": self.name, "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 8}, headers={"Authorization": "Bearer " + s} if s else None)
            r.text = r.read()  # it counts once it is read to its end
            return r
        small = sam.api("POST", "/keys", {"name": "small", "kind": "user", "limit": {"tokens": 5, "every": "day"}})
        check(small["key"]["limit"]["used"] == 0 and ask(sam, small["secret"]).status == 200, "the first answer is within the limit")
        limit = lambda name="small": next(x for x in sam.api("GET", "/keys") if x["name"] == name)["limit"]
        l = wait("the use", lambda: (x := limit())["used"] and x, 10)
        check(l["most"] == 5 and l["used"] > 5 and 0 < l["resets"] - time.time() <= 86400 and limit("laptop") is None, f"limit: {l}")
        r = ask(sam, small["secret"])
        e = json.loads(r.text)["error"]
        check(r.status == 429 and e["code"] == "insufficient_quota" and "5 tokens" in e["message"] and r.headers["x-should-retry"] == "false", f"over the limit: {r.status} {e}")
        check(models(small["secret"]).status == 200 and ask(sam, secret).status == 200, "the list of models and other keys still work")
        path = "/keys/" + small["key"]["id"]
        sam.api("PUT", path, {"limit": None}, expect=403)
        a.api("PUT", path, {"limit": {"tokens": 0, "every": "day"}}, expect=400)
        a.api("PUT", path, {"limit": {"tokens": 5, "every": "total"}})
        check(ask(sam, small["secret"]).status == 429, "over the limit for good")
        a.api("PUT", path, {"limit": None})
        check(ask(sam, small["secret"]).status == 200, "without a limit")
        a.api("PUT", "/users/sam", {"limit": {"tokens": 5, "every": "month"}})
        a.api("PUT", "/users/sam", {"role": "user"})
        l = sam.api("GET", "/usage/me")["limit"]
        check(l["most"] == 5 and l["used"] > 5 and l["every"] == "month", f"the limit of a person stays when something else changes: {l}")
        check([ask(sam).status, ask(sam, secret).status] == [429, 429], "a person's limit counts in the browser and for every key")
        a.api("PUT", "/users/sam", {"limit": None})
        check(ask(sam).status == 200, "without a limit")
        step("Weeks, 5 hours, credits and presets")
        plans = a.api("GET", "/limits")["plans"]
        check(plans["zone"] is None and [p["name"] for p in plans["presets"]] == ["Standard", "Pro", "Ultra", "Max"], f"presets: {plans}")
        sam.api("PUT", "/limits", plans, expect=403)
        a.api("PUT", "/limits", {**plans, "zone": "Nowhere/Else"}, expect=400)
        week = {"most": 10**9, "every": "week", "five_hours": 5}
        a.api("PUT", path, {"limit": {**week, "most": 4}}, expect=400)  # more in 5 hours than in the week
        a.api("PUT", path, {"limit": week})
        r = ask(sam, small["secret"])
        e, wait_s = json.loads(r.text)["error"], int(r.headers["retry-after"])
        check(r.status == 429 and "these 5 hours" in e["message"] and 0 < wait_s <= 5 * 3600 and abs(e["resets_at"] - time.time() - wait_s) < 5, f"over the 5 hours: {r.status} {e}")
        a.api("PUT", path, {"limit": {**week, "most": 5}})
        e = json.loads(ask(sam, small["secret"]).text)["error"]
        check("this week" in e["message"] and "(UTC time)" in e["message"] and e["resets_at"] % 86400 == 0, f"over the week: {e}")
        a.api("PUT", path, {"limit": {"unit": "credits", "most": 1, "every": "week"}})
        check(ask(sam, small["secret"]).status == 429 and limit()["used"] > 1, f"over a millionth of a credit: {limit()}")
        a.api("PUT", path, {"limit": {"preset": "Gold"}}, expect=400)
        a.api("PUT", path, {"limit": {"preset": "Pro"}})
        check(ask(sam, small["secret"]).status == 200 and limit()["most"] == 20_000_000, f"a preset: {limit()}")
        plans.update(day=2, zone="America/New_York")
        plans["presets"][1]["tokens"] = {"week": 7, "five_hours": 6}
        a.api("PUT", "/limits", plans)
        e = json.loads(ask(sam, small["secret"]).text)["error"]
        check(limit()["most"] == 7 and "7 tokens" in e["message"] and "Wednesday" in e["message"] and "New York time" in e["message"], f"who has a preset gets its change: {e}")
        a.api("PUT", path, {"limit": None})
        step("Ask for more, and get it with one tap")
        asks = lambda: [x for x in a.api("GET", "/overview")["alerts"] if x.get("ask")]
        plans["presets"][0]["tokens"] = {"week": 100000, "five_hours": 5}
        a.api("PUT", "/limits", plans)
        sam.api("POST", "/usage/ask", {}, expect=404)  # no limit
        a.api("PUT", "/users/sam", {"limit": {"most": 10**9, "every": "week"}})
        sam.api("POST", "/usage/ask", {}, expect=409)  # most of it is left
        r = ask(sam, secret)
        check(r.status == 200 and r.headers["x-halos-limit-used-percent"] == "0" and int(r.headers["x-halos-limit-resets-at"]) > time.time(), f"apps see how much is used: {r.headers}")
        a.api("PUT", "/users/sam", {"limit": {"preset": "Standard"}})
        check(ask(sam).status == 429, "the 5 hours are used up")
        sam.api("POST", "/usage/ask", {})
        sam.api("POST", "/usage/ask", {})
        sam.api("POST", "/usage/ask", {"key": "nobodys"}, expect=404)
        check([x["ask"] for x in asks()] == ["user:sam"] and sam.api("GET", "/usage/me")["limit"]["asked"] == "waiting", f"one alert: {asks()}")
        sam.api("POST", "/usage/answer", {"id": "user:sam", "yes": True}, expect=403)
        a.api("POST", "/usage/answer", {"id": "user:sam", "yes": False})
        check(not asks() and sam.api("GET", "/usage/me")["limit"]["asked"] == "no" and ask(sam).status == 429, "a no changes nothing")
        sam.api("POST", "/usage/ask", {}, expect=429)
        a.api("POST", "/usage/answer", {"id": "user:sam", "yes": True}, expect=404)
        a.api("PUT", "/users/sam", {"limit": None})
        a.api("PUT", path, {"limit": {"preset": "Standard"}})
        check(ask(sam, small["secret"]).status == 429, "the key's 5 hours are used up")
        sam.api("POST", "/usage/ask", {"key": small["key"]["id"]})
        a.api("POST", "/usage/answer", {"id": asks()[0]["ask"], "yes": True})
        check(limit()["used"] == 0 and limit()["asked"] is None and ask(sam, small["secret"]).status == 200, f"a yes starts it again: {limit()}")
        a.api("PUT", path, {"limit": None})
        step("More requests than the engine takes at once")
        results = []
        many = [threading.Thread(target=lambda c=c, s=s: results.append(ask(c, s).status)) for c, s in [(sam, secret)] * 7 + [(a, None)] * 7]
        for t in many:
            t.start()
        for t in many:
            t.join(120)
        check(results == [200] * 14, f"all get their answer: {results}")
        step("What it cost here, and what the tokens cost")
        sam.api("GET", "/costs", expect=403)
        check(sam.api("GET", "/overview")["own"] == [], "only an admin sees what halOS uses")
        a.api("POST", "/costs/prices")
        c = a.api("GET", "/costs?range=all")
        m = next(x for x in c["models"] if x["id"] == a.api("GET", "/overview")["engines"][0]["model"]["id"])
        check(m["requests"] > 3 and m["input"] >= m["cached"] and m["price"]["price"]["output"] > 0 and m["price"]["how"] in ("same", "name", "size", "base"), f"model: {m}")
        total = usage()["total"]
        check(total["input_cost"] > 0 and total["output_cost"] > 0 and m["input_cost"] + m["output_cost"] > 0, f"costs of the tokens: {total} {m}")
        price = m["price"]["price"]
        for streamed in (False, True):
            r = a.raw("POST", "/v1/chat/completions", {"model": self.name, "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 5, "stream": streamed, **({"stream_options": {"include_usage": True}} if streamed else {})}).read().decode()
            body = json.loads(r) if not streamed else next(e for e in (json.loads(l[6:]) for l in r.splitlines() if l.startswith("data: {")) if e.get("usage"))
            u = body["usage"]
            known = u.get("prompt_tokens_details", {}).get("cached_tokens", 0)
            want = ((u["prompt_tokens"] - known) * price["input"] + known * (price.get("cached") if price.get("cached") is not None else price["input"]) + u["completion_tokens"] * price["output"]) / 1e6
            check(abs(u["cost"] - want) < 1e-9, f"usage.cost: {u}, {price}")
        money = sam.api("GET", "/money")
        check(money["rates"]["GBP"] == 0.6 and money["own"] is None, f"money: {money}")
        sam.api("PUT", "/money", {"currency": "GBP"})
        check(sam.api("GET", "/money")["own"] == "GBP" and a.api("GET", "/money")["own"] is None, "each has their own currency")
        sam.api("PUT", "/money", {"currency": "pounds"}, expect=400)
        check(sam.api("GET", "/usage/me")["cost_month"] > 0, "a person sees what their tokens cost")
        total = usage()["total"]
        c = a.api("GET", "/costs?range=all")
        check(sum(x["input"] + x["output"] for x in c["models"]) == total["input"] + total["output"], f"the models should add up: {c['models']} {total}")
        e = c["energy"]
        check(e["idle_wh"] > 0 and e["idle_s"] > 0 and c["settings"]["per_kwh"] is None and c["list"]["models"] == 4, f"costs: {c}")
        mine = {**c["settings"], "currency": "EUR", "per_dollar": 0.9, "per_kwh": 0.14, "extra_watts": 10, "paid": 2000, "prices": {m["id"]: {"input": 1, "output": 2}}}
        a.api("PUT", "/costs", mine)
        c = a.api("GET", "/costs?range=7d")
        check(c["settings"]["per_kwh"] == 0.14 and next(x for x in c["models"] if x["id"] == m["id"])["price"]["how"] == "yours", f"with own prices: {c}")
        for bad in ({"currency": "euro"}, {"per_dollar": 0}, {"per_kwh": -1}, {"prices": {"x": {"input": -1, "output": 1}}}):
            a.api("PUT", "/costs", {**mine, **bad}, expect=400)
        sam.api("POST", "/me/password", {"current": "sams long password", "password": "a new long password"})
        Client(self.base).api("POST", "/login", {"name": "sam", "password": "a new long password"})
        a.api("DELETE", "/users/halos_admin", expect=(400, 403, 409, 422))
        chat = "/chats/" + "0a" * 16
        sam.api("PUT", chat, {"title": "Mine", "messages": [{"role": "user", "text": "secret"}]})
        check([c["title"] for c in sam.api("GET", "/chats")] == ["Mine"] and sam.api("GET", chat)["messages"][0]["text"] == "secret", "a chat is kept")
        check(a.api("GET", "/chats") == [], "nobody sees another person's chats")
        a.api("GET", chat, expect=404)
        sam.api("GET", "/chats/list", expect=404)
        t = usage()["total"]
        a.api("DELETE", "/users/sam")
        gone = [x for x in usage()["rows"] if x["removed"]]
        check({x["kind"] for x in gone} == {"user", "key"} and usage()["total"] == t, f"the totals keep what a removed user used: {usage()}")
        sam.api("GET", "/overview", expect=401)
        check(Client(self.base).raw("GET", "/v1/models", headers={"Authorization": "Bearer " + secret}).status == 401, "a removed user's key still works")
        a.api("POST", "/users", {"name": "sam", "password": "another sams password", "role": "user"})
        sam.api("POST", "/login", {"name": "sam", "password": "another sams password"})
        check(sam.api("GET", "/chats") == [], "a new user gets the chats of an old one with that name")
        a.api("DELETE", "/users/sam")

    def memories(self):
        a = self.admin
        step("Memories: a person's own, and the keys that may use them")
        a.api("POST", "/users", {"name": "sam", "password": "sams long password", "role": "user"})
        sam = Client(self.base)
        sam.api("POST", "/login", {"name": "sam", "password": "sams long password"})
        a.api("POST", "/keys", {"name": "spy", "kind": "user", "owner": "sam", "memory": "read"}, expect=403)
        a.api("POST", "/keys", {"name": "proxy", "kind": "service", "memory": "read"}, expect=403)
        key = lambda name, **more: sam.api("POST", "/keys", {"name": name, "kind": "user", **more})["secret"]
        none, read, write = key("no memories"), key("reader", memory="read"), key("laptop", memory="write")

        def app(secret, method, path, body=None, headers=None):
            auth = {"Authorization": "Bearer " + secret} if secret else {}
            r = Client(self.base).raw(method, path, body, {**auth, **(headers or {})})
            text = r.read()
            return r.status, json.loads(text) if text else None

        note = {"title": "Tests", "text": "Run cargo test", "project": "halos"}
        for secret, want in ((None, 401), (none, 403), (read, 403)):
            check((got := app(secret, "POST", "/v1/memories", note))[0] == want, f"saving with this key: {got}")
        sam.api("GET", "/memories")
        check(sam.raw("GET", "/v1/memories").status == 401, "/v1/memories takes only a key, not the browser's sign-in")
        status, saved = app(write, "POST", "/v1/memories", note)
        check(status == 200 and saved["by"] == "laptop", f"saving: {status} {saved}")
        status, found = app(read, "GET", "/v1/memories?q=cargo")
        check(status == 200 and [m["id"] for m in found["memories"]] == [saved["id"]], f"search: {status} {found}")
        status, changed = app(write, "PUT", "/v1/memories/" + saved["id"], {**note, "text": "Run cargo test --locked"})
        check(status == 200 and changed["created"] == saved["created"], f"change: {status} {changed}")
        check(app(read, "DELETE", "/v1/memories/" + saved["id"])[0] == 403, "a key that reads deleted something")
        mine = sam.api("GET", "/memories")
        check(mine["count"] == 1 and mine["projects"] == ["halos"] and 0 < mine["used"] < mine["most"] == 100_000_000, f"sam's page: {mine}")
        check(a.api("GET", "/memories")["items"] == [], "an admin sees another person's memories")
        a.api("PUT", "/memories/" + saved["id"], note, expect=404)
        a.api("DELETE", "/memories/" + saved["id"], expect=404)
        r = sam.raw("GET", "/api/memories/download")
        check("attachment" in r.headers["Content-Disposition"] and json.loads(r.read())[0]["title"] == "Tests", "download")

        step("Memories over MCP")
        rpc = lambda method, params={}: {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
        status, r = app(read, "POST", "/v1/mcp", rpc("initialize", {"protocolVersion": "2025-06-18"}))
        check(status == 200 and r["result"]["serverInfo"]["name"] == "halos-memories", f"initialize: {status} {r}")
        status, r = app(write, "POST", "/v1/mcp", rpc("tools/call", {"name": "memory_search", "arguments": {"query": "locked"}}))
        check(status == 200 and saved["id"] in r["result"]["content"][0]["text"], f"search: {status} {r}")
        check(app(none, "POST", "/v1/mcp", rpc("tools/list"))[0] == 403, "a key without memories listed the tools")
        check(app(write, "POST", "/v1/mcp", rpc("tools/list"), {"Origin": "http://evil.example"})[0] == 403, "a page of elsewhere")
        check(app(write, "GET", "/v1/mcp")[0] == 405, "halOS has no stream to GET")

        step("Room for memories")
        sam.api("GET", "/memory-room", expect=403)
        room = a.api("GET", "/memory-room")
        check(room["each_mb"] == 100 and room["all_mb"] == 1000 and all("title" not in p for p in room["people"]), f"room: {room}")
        a.api("PUT", "/users/sam", {"memory_mb": 0})
        status, r = app(write, "POST", "/v1/memories", note)
        check(status == 507 and "Delete some" in r["error"], f"a full room: {status} {r}")
        a.api("PUT", "/users/sam", {"memory_mb": None})
        check(app(write, "POST", "/v1/memories", note)[0] == 200, "room again")
        a.api("DELETE", "/users/sam")
        a.api("POST", "/users", {"name": "sam", "password": "another sams password", "role": "user"})
        sam.api("POST", "/login", {"name": "sam", "password": "another sams password"})
        check(sam.api("GET", "/memories")["count"] == 0, "a new user gets the memories of an old one with that name")
        a.api("DELETE", "/users/sam")

    def sleep(self):
        a = self.admin
        state = lambda: self.engine()["state"]
        ask = lambda **more: {"model": self.name, "messages": [{"role": "user", "content": "Good morning"}], **more}
        step("The engine sleeps when nobody uses it, and a request wakes it")
        a.api("PUT", "/sleep", {"minutes": 10**6}, expect=400)
        before, models = self.engine(), json.loads(a.raw("GET", "/v1/models").read())
        check(before["load_seconds"], f"how long the last start took is missing: {before}")
        # While developing a minute is a second.
        a.api("PUT", "/sleep", {"minutes": 4})
        wait("the engine to fall asleep", lambda: state() == "asleep", 30)
        e = self.engine()
        check((e["model_name"], e["context"]) == (before["model_name"], before["context"]) and e["since"], f"what a sleeping engine still tells: {e}")
        check(json.loads(a.raw("GET", "/v1/models").read()) == models, "the list of models while it sleeps")
        check(json.loads(a.raw("GET", "/v1/models/" + self.name).read())["id"] == self.name and a.raw("GET", "/v1/models/none").status == 404, "one model while it sleeps")
        time.sleep(3)
        check(state() == "asleep", "asking for the models must not wake it")
        check(Client(self.base).raw("POST", "/v1/chat/completions", ask()).status == 401 and state() == "asleep", "a stranger must not wake it")
        got = {}
        def plain():
            r = a.raw("POST", "/v1/chat/completions", ask(max_tokens=5))
            got["plain"] = r.status, json.loads(r.read())
        def anthropic():
            got["anthropic"] = a.raw("POST", "/v1/messages", ask(max_tokens=5, stream=True)).read().decode()
        others = [threading.Thread(target=f) for f in (plain, anthropic)]
        [x.start() for x in others]
        t = time.time()
        r = a.raw("POST", "/v1/chat/completions", ask(stream=True))
        first = r.readline()
        check(r.status == 200 and first.startswith(b":") and time.time() - t < 2, f"a stream must say at once that it is alive: {first}")
        check(state() == "starting", f"it should be starting: {state()}")
        rest = r.read().decode()
        check("data: {" in rest and rest.rstrip().endswith("data: [DONE]"), f"the answer after waking: {rest[-300:]}")
        [x.join(60) for x in others]
        check(got["plain"][0] == 200 and got["plain"][1]["choices"], f"a request that isn't streamed waits too: {got['plain']}")
        check("message_stop" in got["anthropic"] and "event: error" not in got["anthropic"], f"the Anthropic API after waking: {got['anthropic'][-300:]}")
        step("It doesn't fall asleep in the middle of an answer, and starts and stops as always")
        a.api("PUT", "/sleep", {"minutes": 1})
        r = a.raw("POST", "/v1/chat/completions", ask(stream=True, messages=[{"role": "user", "content": "Write a long story. " * 40}]))
        text = r.read().decode()
        check(text.rstrip().endswith("data: [DONE]"), f"the answer broke off: {text[-300:]}")
        wait("it to sleep again", lambda: state() == "asleep", 30)
        a.api("PUT", "/sleep", {"minutes": 0})
        a.api("POST", "/engines/halogen/start")
        self.running()
        time.sleep(7)
        check(state() == "running", "it fell asleep although that is off")
        a.api("PUT", "/sleep", {"minutes": 1})
        wait("it to sleep once more", lambda: state() == "asleep", 30)
        a.api("POST", "/engines/halogen/stop")
        check(state() == "stopped", f"stopped while asleep, but it is {state()}")
        check(a.raw("POST", "/v1/chat/completions", ask()).status == 503, "a stopped engine must not wake")
        a.api("PUT", "/sleep", {"minutes": 0})
        a.api("POST", "/engines/halogen/start")
        self.running()
        for r in ("live", "5m", "1h", "30d"):
            h = a.api("GET", f"/metrics?range={r}&zone=-18000")
            check(h["points"] and len(h["points"]) == len(h["tops"]) <= 32 and h["now"] and h["step"] >= 3, f"the chart for {r}: {h}")

    def self_test(self, sleep, sound, engines=False):
        """Runs the self-test and returns what it found, by title."""
        a = self.admin
        a.api("POST", "/self-test", {"sleep": sleep, "sound": sound, "engines": engines})
        a.api("POST", "/self-test", {"sleep": False, "sound": False}, expect=409)
        r = wait("the self-test", lambda: (lambda s: s["step"] is None and s)(a.api("GET", "/self-test")), 120)["report"]
        check(r["finished"], f"not finished: {r}")
        return {c["title"]: c for c in r["checks"]}

    def selftest(self):
        a = self.admin
        step("The self-test says what works and leaves the engine as it was")
        before = self.engine()
        config = a.api("GET", "/engines/halogen")["config"]
        found = self.self_test(sleep=True, sound=True)
        check(not [c for c in found.values() if c["result"] == "problem"], f"problems: {found}")
        for title in ("Graphics", "NPU", "Chat", "Power reading", "Sleep and wake"):
            check(found[title]["result"] == "works", f"{title}: {found.get(title)}")
        check("tokens a second" in found["Chat"]["text"], found["Chat"]["text"])
        check(found["Music and sounds"]["result"] == "skipped", f"there is no sound model yet: {found}")
        after = self.engine()
        check((after["state"], after["model"]["id"]) == ("running", before["model"]["id"]), f"as before: {after}")
        check(a.api("GET", "/engines/halogen")["config"] == config, "the settings changed")
        found = self.self_test(sleep=False, sound=False)
        check(found["Sleep and wake"]["result"] == "skipped", f"left out: {found}")
        step("The self-test of a stopped engine starts nothing")
        a.api("POST", "/engines/halogen/stop")
        wait("the stop", lambda: self.engine()["state"] == "stopped", 30)
        found = self.self_test(sleep=True, sound=True)
        check([found[t]["result"] for t in ("Chat", "Sleep and wake")] == ["skipped", "skipped"], f"stopped: {found}")
        check(self.engine()["state"] == "stopped", "it was started")
        a.api("POST", "/engines/halogen/start")
        self.running()

    def second(self):
        a, nobody = self.admin, Client(self.base)
        step("A second model stays loaded beside the first, and apps use either by name")
        first = self.engine()["model"]["id"]
        v = a.api("GET", "/second")
        check(v["state"] == "off" and v["chosen"] is None, f"at first: {v}")
        other = next(c for c in v["choices"] if c["model"] != first and c["fits"] and c["engine"] == "halogen")
        want = {"model": other["model"], "engine": other["engine"], "context": 32768}
        a.api("PUT", "/second", {**want, "context": 1000}, expect=400)
        a.api("PUT", "/second", {**want, "model": "nothing"}, expect=400)
        a.api("PUT", "/second", want)
        state = lambda: a.api("GET", "/second")
        now = wait("the second model", lambda: (lambda v: v["state"] == "running" and v)(state()), 90)
        name, main = now["call"], self.engine()["model_name"]
        check(name and name != main, f"both are called {name}: {now}")
        check(now["memory"]["first"] > 0 and now["memory"]["second"] > 0, f"memory: {now}")
        a.api("PUT", "/switching", {"on": True, "admins_only": False, "keep": 1, "off": {}})
        bearer = {"Authorization": "Bearer " + a.api("POST", "/keys", {"name": "two", "kind": "user"})["secret"]}
        ask = lambda model: nobody.raw("POST", "/v1/chat/completions", {"model": model, "max_tokens": 5, "messages": [{"role": "user", "content": "Good morning"}]}, bearer, timeout=60)
        for model, answers in ((name, name), (other["model"], name), (main, main), ("some-other-name", main)):
            r = ask(model)
            got = json.loads(r.read())
            check(r.status == 200 and got.get("model") == answers, f"asked {model}: {r.status} {got}")
        listed = [m["id"] for m in json.loads(nobody.raw("GET", "/v1/models", headers=bearer).read())["data"]]
        check(main in listed and name in listed, f"the list: {listed}")
        step("Its answers count like any other: for the key, against its limit, and in Costs")
        in_costs = lambda: next((x["input"] + x["output"] for x in a.api("GET", "/costs?range=all")["models"] if x["id"] == other["model"]), 0)
        before = in_costs()
        tiny = a.api("POST", "/keys", {"name": "tiny", "kind": "user", "limit": {"tokens": 5, "every": "day"}})
        def one():
            r = nobody.raw("POST", "/v1/chat/completions", {"model": name, "max_tokens": 8, "messages": [{"role": "user", "content": "Hi"}]}, {"Authorization": "Bearer " + tiny["secret"]}, timeout=60)
            return r.status, r.read()
        status, body = one()
        used = json.loads(body)["usage"]
        check(status == 200, f"the first answer is within the limit: {status} {body}")
        row = wait("the key's use", lambda: (lambda x: x["requests"] and x)(next((x for x in a.api("GET", "/usage?range=all")["rows"] if (x["kind"], x["name"]) == ("key", "tiny")), {"requests": 0})), 10)
        check((row["input"], row["output"]) == (used["prompt_tokens"], used["completion_tokens"]), f"the key's row: {row}, the answer said {used}")
        status, body = one()
        check(status == 429, f"over its limit: {status} {body}")
        check(in_costs() >= before + used["prompt_tokens"] + used["completion_tokens"], f"costs: {before}, then {in_costs()}")
        step("The model of the second one can't be deleted")
        a.api("DELETE", "/models/" + other["model"], expect=409)
        step("It stops while the first model starts again, and comes back")
        t = int(time.time())
        a.api("POST", "/engines/halogen/restart")
        wait("the second model to stop", lambda: state()["state"] in ("waiting", "starting"), 30)
        self.running(after=t)
        wait("the second model again", lambda: state()["state"] == "running", 90)
        step("It doesn't run while the first one is stopped")
        a.api("POST", "/engines/halogen/stop")
        wait("the second model to wait", lambda: state()["state"] == "waiting", 30)
        r = ask(name)
        check(r.status == 503, f"with nothing running: {r.status} {r.read()}")
        a.api("POST", "/engines/halogen/start")
        self.running()
        a.api("PUT", "/switching", {"on": False, "admins_only": False, "keep": 1, "off": {}})
        a.api("PUT", "/second", {"model": None})
        check(state()["state"] == "off", f"off: {state()}")
        r = ask(name)
        got = r.read().decode()
        check(r.status == 404 and f"loaded: {main}" in got, f"its name is the first engine's business now: {r.status} {got}")
        listed = [m["id"] for m in json.loads(nobody.raw("GET", "/v1/models", headers=bearer).read())["data"]]
        check(name not in listed, f"the list: {listed}")

    def switching(self):
        a, nobody = self.admin, Client(self.base)
        step("A request loads the model it names, once an admin turns that on")
        first = self.engine()["model"]["id"]
        fits = [m for m in a.api("GET", "/models")["recommended"] if m["engine"] == "halogen" and m["format"] == "native" and m["estimate"]["verdict"] != "too_big" and m["id"] != first]
        other = min(fits, key=lambda m: m["download"])["id"]
        self.finish(a.api("POST", "/models/download", {"catalog": other})["job"])
        bearer = {"Authorization": "Bearer " + a.api("POST", "/keys", {"name": "switcher", "kind": "user"})["secret"]}
        ask = lambda model, **more: {"model": model, "max_tokens": 5, "messages": [{"role": "user", "content": "Good morning"}], **more}
        send_ = lambda body, path="/v1/chat/completions": nobody.raw("POST", path, body, bearer, timeout=120)
        loaded = lambda: (lambda e: (e["model"]["id"], e["state"]))(self.engine())
        listed = lambda: [m["id"] for m in json.loads(nobody.raw("GET", "/v1/models", headers=bearer).read())["data"]]
        r = send_(ask(other))
        check(loaded() == (first, "running"), f"switching is off, but {loaded()} after {r.status}")
        check(listed() == [self.name], f"the list while it is off: {listed()}")
        off = a.api("GET", "/switching")
        check(off["on"] is False and len(off["models"]) == 2, f"switching at first: {off}")
        put = lambda **more: a.api("PUT", "/switching", {"on": True, "admins_only": False, "keep": 1, "off": {}, **more})
        put()
        check(other in listed() and listed()[0] == self.name, f"the list: {listed()}")
        check(json.loads(nobody.raw("GET", "/v1/models/" + other, headers=bearer).read())["id"] == other, "one model of the list")
        t = time.time()
        r = send_(ask(other, stream=True))
        line = r.readline()
        check(r.status == 200 and line.startswith(b":") and time.time() - t < 3, f"a stream must say at once that it is alive: {line}")
        rest = r.read().decode()
        check("data: {" in rest and rest.rstrip().endswith("data: [DONE]"), f"the answer after switching: {rest[-400:]}")
        check(loaded() == (other, "running"), f"after the switch: {loaded()}")
        second = self.engine()["model_name"]
        step("It goes back for a request that isn't streamed, by the name the engine used")
        r = send_(ask(self.name))
        answer = json.loads(r.read())
        check(r.status == 200 and answer["choices"] and loaded() == (first, "running"), f"back again: {r.status} {answer} {loaded()}")
        step("A name halOS doesn't know is answered by the loaded model")
        r = send_(ask("some-other-name"))
        check(r.status == 200 and loaded() == (first, "running"), f"unknown name: {r.status} {r.read()} {loaded()}")
        step("Requests for two models all get an answer, each from its own")
        time.sleep(2)
        got = {}
        def one(i, model):
            r = send_(ask(model))
            got[i] = r.status, json.loads(r.read()).get("model"), model
        all_ = [threading.Thread(target=one, args=(i, m)) for i, m in enumerate([second, self.name, second, self.name])]
        for x in all_:
            x.start()
            time.sleep(0.1)
        [x.join(120) for x in all_]
        check(len(got) == 4 and all(s == 200 and m == w for s, m, w in got.values()), f"each its own: {got}")
        step("Once another model has waited long enough, nothing goes ahead of it, by no name either")
        self.running()
        here, there = (self.name, second) if self.engine()["model"]["id"] == first else (second, self.name)
        got = {}
        def start(who, model, send=send_, **more):
            def one():
                r = send(ask(model, **more))
                body = json.loads(r.read())
                got[who] = r.status, body.get("model"), body
            t = threading.Thread(target=one)
            t.start()
            return t
        # A long prompt keeps the stand-in reading for some seconds.
        long_ = lambda: [{"role": "user", "content": f"{time.time()} " + "word " * 20000}]
        time.sleep(2)
        reading = start("reading", here, messages=long_())
        time.sleep(0.5)
        other_one = start("there", there)
        time.sleep(2)
        nameless = start("nameless", "some-other-name")
        nameless.join(3)
        check(nameless.is_alive() and "reading" not in got, f"it went ahead: {got}")
        [x.join(120) for x in (reading, other_one, nameless)]
        check(all(got[w][:2] == (200, m) for w, m in (("reading", here), ("there", there), ("nameless", there))), f"in turn: {got}")
        step("An admin says which models can be loaded, and who may")
        self.running()
        now_ = self.engine()["model"]["id"]
        gone = other if now_ == first else first
        key_ = gone
        put(off={key_: True})
        check(gone not in listed(), f"a model that is off is listed: {listed()}")
        r = send_(ask(gone))
        check(r.status == 403 and "admin" in json.loads(r.read())["error"]["message"], f"a model that is off: {r.status}")
        put(off={key_: False}, admins_only=True)
        a.api("POST", "/users", {"name": "swapper", "password": PASSWORD, "role": "user"})
        user = Client(self.base)
        user.api("POST", "/login", {"name": "swapper", "password": PASSWORD})
        r = user.raw("POST", "/v1/chat/completions", ask(gone))
        check(r.status == 403, f"a user who may not switch: {r.status} {r.read()}")
        check(loaded() == (now_, "running"), f"nothing changed: {loaded()}")
        step("Where only admins load, a standard user's waiting request doesn't bring a model back")
        here, there = (self.name, second) if now_ == first else (second, self.name)
        theirs = lambda body: user.raw("POST", "/v1/chat/completions", body, timeout=120)
        got.clear()
        time.sleep(2)
        reading = start("reading", here, messages=long_())
        time.sleep(0.5)
        other_one = start("there", there)
        time.sleep(2)
        waiting = start("user", here, send=theirs)
        [x.join(120) for x in (reading, other_one, waiting)]
        check(got["reading"][0] == got["there"][0] == 200 and got["user"][0] == 403, f"who may load: {got}")
        time.sleep(3)
        check(self.engine()["model_name"] == there, f"the old model came back: {loaded()}")
        a.api("DELETE", "/users/swapper")
        put(on=False)
        a.api("POST", "/engines/halogen/use", {"model": first})
        self.running()

    def uninstall(self):
        a = self.admin
        over = lambda: a.api("GET", "/overview")
        sound = lambda: over()["sound_engine"]
        free = lambda: over()["system_drive"]["free"]
        coming = lambda id_: any(j["engine"] == id_ and j["state"] == "running" for j in over()["jobs"] if j["kind"] == "image")
        step("An engine is uninstalled: not while it runs, and then it is off the drive")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": self.model["id"]})
        self.running(after=t)
        e = self.engine()
        check(e["installed"] and e["disk"] > 0 and not e["installing"], f"installed: {e}")
        # A start that didn't work, so that something is said about this engine.
        ran_with = a.api("GET", "/engines/halogen")["config"]
        a.api("PUT", "/engines/halogen/config", {**ran_with, "extra": {**ran_with["extra"], "HALOGEN_AGENT_GUARD": "nonsense"}})
        wait("the way back", lambda: self.engine()["state"] == "running" and over()["failed_start"], 60)
        p = a.api("GET", "/engines/halogen/uninstall")
        check("running" in p["blocked"] and p["disk"] == e["disk"], f"while it runs: {p}")
        a.api("POST", "/engines/halogen/uninstall", {}, expect=409)
        a.api("POST", "/engines/nothing/uninstall", {}, expect=404)
        a.api("POST", "/engines/bench/install", {}, expect=400)
        with_it_running = a.api("POST", "/backup", {"password": "backup password"})
        a.api("POST", "/engines/halogen/stop")
        wait("the engine to stop", lambda: self.engine()["state"] == "stopped", 30)
        p = a.api("GET", "/engines/halogen/uninstall")
        check(p["blocked"] is None and p["versions"] >= 1 and self.model["name"] in p["models"], f"what it would do: {p}")
        before, config = free(), a.api("GET", "/engines/halogen")["config"]
        freed = a.api("POST", "/engines/halogen/uninstall", {})["freed"]
        check(freed == p["disk"] and free() == before + freed, f"it freed {freed} of {p['disk']}, and {free() - before} more is free")
        e = self.engine()
        check(not e["installed"] and e["disk"] == 0 and not e["active"] and e["state"] == "stopped" and e["model"]["id"] == self.model["id"], f"uninstalled: {e}")
        check(a.api("GET", "/engines/halogen")["config"] == config, "its settings stay")
        check(over()["failed_start"] is None, f"what was said about its start goes with it: {over()['failed_start']}")
        check(any(x["id"] == self.model["id"] for x in a.api("GET", "/models")["installed"]), "its models stay")
        step("Nothing brings it back by itself: not the self-test, nor an app")
        self.self_test(sleep=False, sound=False, engines=True)
        ask_for = lambda model: a.raw("POST", "/v1/chat/completions", {"model": model, "max_tokens": 5, "messages": [{"role": "user", "content": "Hi"}]})
        check(ask_for(self.name).status == 503, "no engine is running")
        check(not self.engine()["installed"] and not coming("halogen"), f"something downloaded it: {self.engine()}")
        step("Nor does a backup that was made while it ran")
        a.api("POST", "/backup/restore", {"password": "backup password", "file": with_it_running})
        time.sleep(3)
        e = self.engine()
        check(not e["installed"] and e["state"] == "stopped" and not e["active"] and not coming("halogen"), f"the restore brought it back: {e}")
        step("Starting it installs it again, with the model and settings it had")
        a.api("POST", "/engines/halogen/start")
        self.running()
        e = self.engine()
        check(e["installed"] and e["model"]["id"] == self.model["id"] and a.api("GET", "/engines/halogen")["config"] == config, f"back: {e}")
        step("Another engine is installed ahead of time, and uninstalled")
        llama = lambda: next(x for x in over()["engines"] if x["id"] == "llama")
        if not llama()["installed"]:
            a.api("POST", "/engines/llama/install", {})
            wait("llama.cpp to install", lambda: llama()["installed"] and not llama()["installing"], 30)
        check(self.engine()["state"] == "running", "installing one leaves the running engine alone")
        gguf = next((m for m in a.api("GET", "/models")["installed"] if m["engine"] == "llama"), None)
        if not gguf:
            self.finish(a.api("POST", "/models/download", {"source": "huggingface", "repo": "ggml-org/Qwen4-35B-A3B-GGUF"})["job"])
            gguf = next(m for m in a.api("GET", "/models")["installed"] if m["engine"] == "llama")
        a.api("POST", "/engines/llama/use", {"model": gguf["id"]})
        check("Another engine is starting" in a.api("GET", "/engines/halogen/uninstall")["blocked"], "while another starts")
        a.api("POST", "/engines/halogen/uninstall", {}, expect=409)
        wait("llama.cpp to run", lambda: llama()["state"] == "running", 60)
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": self.model["id"]})
        self.running(after=t)
        check(gguf["name"] in a.api("GET", "/engines/llama/uninstall")["models"], "its model is named")
        a.api("POST", "/engines/llama/uninstall", {})
        check(not llama()["installed"] and self.engine()["state"] == "running" and self.engine()["installed"], f"only llama.cpp: {over()['engines']}")
        a.api("PUT", "/switching", {"on": True, "admins_only": False, "keep": 1, "off": {}})
        other = next(m for m in a.api("GET", "/switching")["models"] if m["engine"] == llama()["name"])
        check(other["why_not"] == "engine", f"switching: {other}")
        r = ask_for(other["call"])
        answer = r.read().decode()
        check(r.status == 503 and "installed" in answer and not coming("llama") and not llama()["installed"], f"a request for its model: {r.status} {answer}")
        a.api("PUT", "/switching", {"on": False, "admins_only": False, "keep": 1, "off": {}})
        a.api("DELETE", f"/models/{gguf['id']}")
        step("The sound maker too: a request doesn't download it, and a restored backup doesn't either")
        # One that has no terms to accept, so that the steps of --more find the others as new.
        effect = next(m for m in a.api("GET", "/audio")["models"] if m["makes"] == "Sound effects")
        self.finish(a.api("POST", f"/audio/{effect['id']}/download", {})["job"])
        wait("its program", lambda: sound()["installed"] and not sound()["installing"], 30)
        ask = {"model": effect["id"], "input": "rain on a tin roof", "options": {"duration_sec": 2}}
        check(a.raw("POST", "/v1/audio/speech", ask).status == 200, "a sound")
        saved = a.api("POST", "/backup", {"password": "backup password"})
        check(effect["name"] in a.api("GET", "/engines/audio/uninstall")["models"], "its model is named")
        a.api("POST", "/engines/audio/uninstall", {})
        check((s := sound())["uninstalled"] and not s["installed"] and s["state"] == "ready", f"uninstalled: {s}")
        r = a.raw("POST", "/v1/audio/speech", ask)
        answer = r.read().decode()
        check(r.status >= 400 and "uninstalled" in answer and not coming("audio") and not sound()["installed"], f"a request for speech: {r.status} {answer}")
        t = int(time.time())
        a.api("POST", "/backup/restore", {"password": "backup password", "file": saved})
        self.running(after=t)
        check(sound()["uninstalled"], f"the backup brought it back: {sound()}")
        step("An install that is called off leaves it uninstalled, and the next one brings it")
        a.api("POST", "/engines/audio/install", {})
        a.api("DELETE", "/engines/audio/install")
        wait("the install to end", lambda: not sound()["installing"], 30)
        check((s := sound())["uninstalled"] and not s["install_error"], f"called off: {s}")
        a.api("POST", "/engines/audio/install", {})
        wait("the install", lambda: sound()["installed"] and not sound()["installing"], 30)
        check(not sound()["uninstalled"] and a.raw("POST", "/v1/audio/speech", ask).status == 200, f"a sound again: {sound()}")
        a.api("DELETE", f"/audio/{effect['id']}")
        step("The benchmarks' tools are asked about like the rest, also while there are none")
        check(over()["bench_tools"] is None, "the stand-in downloads none")
        check((p := a.api("GET", "/engines/bench/uninstall"))["blocked"] is None and p["disk"] == 0, f"what it would do: {p}")
        check(a.api("POST", "/engines/bench/uninstall", {})["freed"] == 0, "nothing to free")

    def stop(self):
        a = self.admin
        step("Stop and start the engine, sign out")
        a.api("POST", "/engines/halogen/stop")
        wait("the stop", lambda: self.engine()["state"] == "stopped", 30)
        r = a.raw("POST", "/v1/chat/completions", {"model": self.name, "messages": [{"role": "user", "content": "Hi"}]})
        check(r.status in (502, 503), f"/v1 with the engine stopped answered {r.status}, not 503")
        a.api("POST", "/engines/halogen/start")
        self.running()
        a.api("POST", "/logout")
        check(a.api("GET", "/session")["state"] == "signed_out", "still signed in after logout")
        a.api("GET", "/overview", expect=401)
        step("The sign-in page shows the machine at work, to those who may see it")
        g = wait("the model on the sign-in page", lambda: (v := Client(self.base).api("GET", "/glance"))["state"] == "ready" and v, 30)
        check(g["shown"] and g["model"], f"glance: {g}")
        check(set(g) == {"shown", "state", "model", "size", "tps", "running", "waiting", "folding"}, f"it says more than it should: {g}")
        a.api("POST", "/login", {"name": "halos_admin", "password": PASSWORD})
        a.api("PUT", "/glance/show", {"show": "nobody"})
        check(Client(self.base).api("GET", "/glance") == {"shown": False}, "shown to nobody")
        a.api("PUT", "/glance/show", {"show": "local"})

    def fair(self):
        a, nobody = self.admin, Client(self.base)
        state = lambda: self.engine()["state"]
        row = lambda name: next(x for x in a.api("GET", "/usage?range=all")["rows"] if (x["kind"], x["name"]) == ("key", name))
        step("A client that leaves before the answer is over still pays for its prompt")
        bearer = {"Authorization": "Bearer " + a.api("POST", "/keys", {"name": "leaves", "kind": "user"})["secret"]}
        long = {"model": self.name, "messages": [{"role": "user", "content": "Read all of this. " * 2500}]}
        size = len(json.dumps(long))
        s = send(self.base, "POST", "/v1/chat/completions", {**long, "stream": True}, bearer)
        got = b""
        while b"data: " not in got:
            got += s.recv(4096) or check(False, f"the stream ended early: {got[-300:]}")
        s.close()
        r = wait("its use to be counted", lambda: (x := row("leaves"))["requests"] == 1 and x, 20)
        check(size // 8 <= r["input"] <= size and r["output"] < 50, f"a prompt of {size} bytes that was left at its first piece counted as {r}")
        s = send(self.base, "POST", "/v1/chat/completions", long, bearer)
        time.sleep(0.5)
        s.close()
        r2 = wait("the use of one that never saw an answer", lambda: (x := row("leaves"))["requests"] == 2 and x, 20)
        check(r2["input"] - r["input"] >= size // 8, f"a prompt that was left before the answer began counted as {r2}, after {r}")
        whole = json.loads(nobody.raw("POST", "/v1/chat/completions", {**long, "max_tokens": 4}, bearer).read())["usage"]
        r3 = wait("one that stayed", lambda: (x := row("leaves"))["requests"] == 3 and x, 20)
        check((r3["input"] - r2["input"], r3["output"] - r2["output"]) == (whole["prompt_tokens"], whole["completion_tokens"]), f"an answer that was read to its end counts as it says: {whole}, {r2} then {r3}")
        check(abs(r["input"] - whole["prompt_tokens"]) < whole["prompt_tokens"], f"the estimate {r['input']} is far from the {whole['prompt_tokens']} tokens that the engine counted")
        step("One key gets eight answers at a time")
        slow = {"model": self.name, "stream": True, "messages": [{"role": "user", "content": "Write a long story."}]}
        going = [send(self.base, "POST", "/v1/chat/completions", slow, bearer) for _ in range(8)]
        time.sleep(0.5)
        r = nobody.raw("POST", "/v1/chat/completions", slow, bearer)
        e = json.loads(r.read())["error"]
        check(r.status == 429 and e["code"] == "rate_limit_exceeded" and "at once from this key" in e["message"] and r.headers["Retry-After"], f"the ninth request: {r.status} {e}")
        r = a.raw("POST", "/v1/chat/completions", slow)
        check(r.status == 429 and "at once from this account" in json.loads(r.read())["error"]["message"], f"a key's requests are its owner's too: {r.status}")
        check(nobody.raw("GET", "/v1/models", headers=bearer).status == 429, "the list of models counts as a request too")
        [s.close() for s in going]
        ask = lambda: nobody.raw("POST", "/v1/chat/completions", {**slow, "stream": False, "max_tokens": 4}, bearer)
        wait("room for the next one", lambda: (r := ask()).read() and r.status == 200, 20)
        step("Whoever has no tokens left doesn't wake the engine, and a waiting request has its limits")
        small = a.api("POST", "/keys", {"name": "used up", "kind": "user", "limit": {"tokens": 5, "every": "day"}})
        used = {"Authorization": "Bearer " + small["secret"]}
        check(nobody.raw("POST", "/v1/chat/completions", {**slow, "stream": False, "max_tokens": 8}, used).read(), "the first answer is within the limit")
        wait("the limit to be reached", lambda: next(x for x in a.api("GET", "/keys") if x["name"] == "used up")["limit"]["used"] >= 5, 10)
        a.api("PUT", "/sleep", {"minutes": 3})
        wait("the engine to fall asleep", lambda: state() == "asleep", 40)
        for method, path in (("GET", "/v1/props"), ("DELETE", "/v1/files/none"), ("PUT", "/v1/x"), ("POST", "/v1/chat/completions")):
            r = nobody.raw(method, path, headers=used)
            e = json.loads(r.read())["error"]
            check(r.status == 429 and e["code"] == "insufficient_quota", f"{method} {path} with a key that is used up: {r.status} {e}")
        check(nobody.raw("GET", "/v1/models", headers=used).status == 200, "the list of models still works")
        time.sleep(2)
        check(state() == "asleep", f"a key without tokens woke the engine: {state()}")
        s = send(self.base, "POST", "/v1/chat/completions", None, bearer, length=33 << 20)
        answer = s.recv(4096).decode()
        s.close()
        check(" 413 " in answer.splitlines()[0] and "too much to send while the model wakes up" in answer, f"33 MiB for a sleeping model: {answer[:300]}")
        wait("the start that began before the request was read", lambda: state() in ("starting", "running"), 10)
        a.api("PUT", "/sleep", {"minutes": 0})
        self.running()

    def accounts(self):
        a = self.admin
        step("Every address is only for who it is meant for")
        listed = {f"{m} {p}" for m, p, _ in routes()}
        check(listed == routes_of_halosd(), f"ROUTES in this test and routes() in main.rs differ: {sorted(listed ^ routes_of_halosd())}")
        a.api("POST", "/users", {"name": "kim", "password": "kims long password", "role": "user"})
        nobody, kim = Client(self.base), Client(self.base)
        kim.api("POST", "/login", {"name": "kim", "password": "kims long password"})
        before = a.api("GET", "/users"), a.api("GET", "/overview")["engines"][0]["state"]
        for method, path, who in routes():
            path, body = re.sub(r"\{\w+\}", "none", path), None if method in ("GET", "DELETE") else {}
            if who != "anyone":
                nobody.api(method, path, body, expect=401)
            if who == "admin":
                kim.api(method, path, body, expect=403)
        check((a.api("GET", "/users"), a.api("GET", "/overview")["engines"][0]["state"]) == before, "something changed all the same")

        step("Only halOS's own page changes something with a sign-in")
        other = Client(self.base)
        other.open, other.own = a.open, {}  # the same browser, from a page that isn't halOS's
        new = {"name": "eve", "password": "eves long password", "role": "admin"}
        ask = {"model": getattr(self, "name", "none"), "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 5}
        check("own page" in other.api("POST", "/users", new, expect=403)["error"], "the sentence should say why")
        other.api("POST", "/logout", expect=403)
        other.api("DELETE", "/chats", expect=403)
        check(other.raw("POST", "/v1/chat/completions", ask).status == 403, "/v1 with the sign-in and without the header")
        check(a.raw("POST", "/api/users", new, {"Origin": self.base.rsplit(":", 1)[0] + ":1"}).status == 403, "a page at another port")
        check(a.raw("POST", "/v1/chat/completions", ask, {"Origin": self.base.rsplit(":", 1)[0] + ":1"}).status == 403, "/v1 from a page at another port")
        check(other.api("GET", "/session")["state"] == "ready" and "eve" not in [u["name"] for u in other.api("GET", "/users")], "reading still works, and nothing changed")
        check(a.raw("POST", "/v1/chat/completions", ask).status != 403, "the page's own chat")
        secret = a.api("POST", "/keys", {"name": "an app", "kind": "user"})
        app = Client(self.base)
        app.own = {}
        check(app.raw("POST", "/v1/chat/completions", ask, {"Authorization": "Bearer " + secret["secret"]}).status not in (401, 403), "an app with a key needs no header")
        check(other.raw("POST", "/v1/chat/completions", ask, {"Authorization": "Bearer " + secret["secret"], "Origin": "http://other.example"}).status not in (401, 403), "a key from any page")
        a.api("DELETE", "/keys/" + secret["key"]["id"])
        # Behind a proxy the page has another name than halosd hears.
        check(a.raw("PUT", "/api/users/kim", {"limit": None}, {"Origin": "https://ai.example.org"}).status == 200, "behind a proxy")

        step("Only halos_admin changes its own password")
        a.api("POST", "/users", {"name": "ada", "password": "adas long password", "role": "admin"})
        ada = Client(self.base)
        ada.api("POST", "/login", {"name": "ada", "password": "adas long password"})
        r = ada.api("PUT", "/users/halos_admin", {"password": "a password by ada"}, expect=403)
        check("halos_admin" in r["error"], f"{r}")
        ada.api("PUT", "/users/halos_admin", {"limit": {"every": "day", "tokens": 10**9}})
        ada.api("PUT", "/users/halos_admin", {"limit": None})
        ada.api("PUT", "/users/kim", {"password": "kims other password"})
        check(a.api("GET", "/session")["state"] == "ready", "halos_admin should still be signed in")
        Client(self.base).api("POST", "/login", {"name": "halos_admin", "password": PASSWORD})
        a.api("POST", "/me/password", {"current": PASSWORD, "password": PASSWORD})
        kim.api("POST", "/login", {"name": "kim", "password": "kims other password"})

        step("A person has 50 keys at most, and a key with an admin's limit stays")
        made = [kim.api("POST", "/keys", {"name": f"key {i}", "kind": "user", **({"limit": {"every": "day", "tokens": 5}} if i == 0 else {})})["key"] for i in range(50)]
        check("50 keys" in kim.api("POST", "/keys", {"name": "one more", "kind": "user"}, expect=409)["error"], "the sentence should say how many")
        a.api("POST", "/keys", {"name": "from an admin", "kind": "user", "owner": "kim"}, expect=409)
        a.api("PUT", "/keys/" + made[1]["id"], {"limit": {"every": "day", "tokens": 5}})
        mine = {k["id"]: k for k in kim.api("GET", "/keys")}
        check([mine[k["id"]]["limit_by_admin"] for k in made[:3]] == [False, True, False], "who chose each limit")
        check("admin" in kim.api("DELETE", "/keys/" + made[1]["id"], expect=403)["error"], "the sentence should say who can")
        kim.api("DELETE", "/keys/" + made[0]["id"])  # with a limit of kim's own
        kim.api("DELETE", "/keys/" + made[2]["id"])
        check(len(kim.api("GET", "/keys")) == 48, "two keys should be gone, and the limited one still here")
        a.api("DELETE", "/keys/" + made[1]["id"])
        kim.api("POST", "/keys", {"name": "one more", "kind": "user"})

        step("Wrong passwords wait longer each time, for that account from that address only")
        t, wrong = time.time(), {"name": "kim", "password": "not kims password"}
        for _ in range(5):
            nobody.api("POST", "/login", wrong, expect=401)
        r = nobody.api("POST", "/login", wrong, expect=429)
        check("Try again in" in r["error"], f"{r}")
        nobody.api("POST", "/login", {"name": "kim", "password": "kims other password"}, expect=429)
        Client(self.base).api("POST", "/login", {"name": "ada", "password": "adas long password"})
        check(kim.api("GET", "/usage/me") is not None, "who is signed in stays so")
        s = wait("kim's turn", lambda: (r := nobody.raw("POST", "/api/login", {"name": "kim", "password": "kims other password"})).status == 200 and json.loads(r.read()), 10)
        check(s["user"]["name"] == "kim" and time.time() - t >= 2, f"{s}")
        nobody.api("POST", "/login", wrong, expect=401)  # counted from the start again
        for _ in range(5):
            kim.api("POST", "/me/password", {"current": "not it", "password": "another password"}, expect=403)
        kim.api("POST", "/me/password", {"current": "kims other password", "password": "another password"}, expect=429)
        check(Client(self.base).api("POST", "/login", {"name": "kim", "password": "kims other password"})["state"] == "ready", "signing in has its own count")

        step("Where the settings are open already, no recovery key is tried")
        codes = [nobody.raw("POST", "/api/unlock", {"key": "x"}).status for _ in range(4)]
        check(codes == [200] * 4, f"unlock answered {codes}")
        for name in ("kim", "ada"):
            a.api("DELETE", "/users/" + name)

    def picture(self, path, body, headers=None):
        r = self.admin.raw("POST", path, body, headers)
        text = r.read().decode()
        check(r.status == 200, f"{path}: {r.status} {text[:300]}")
        return base64.b64decode(json.loads(text)["data"][0]["b64_json"])

    def beside(self, model, makes):
        """Makes a sound model the second model, and gives the name its engine has for it."""
        a = self.admin
        choice = next(c for c in a.api("GET", "/second")["choices"] if c["model"] == model)
        check(choice["makes"] == makes and choice["contexts"] == [] and choice["fits"], f"choice: {choice}")
        a.api("PUT", "/second", {"model": model, "engine": "halogen"})
        now = wait("the second model", lambda: (lambda v: v["state"] == "running" and v)(a.api("GET", "/second")), 90)
        return now["call"]

    def chat_goes_on(self, beside):
        """The first model still chats, and the list of models names both."""
        a = self.admin
        main = self.engine()["model_name"]
        r = a.raw("POST", "/v1/chat/completions", {"model": main, "max_tokens": 5, "messages": [{"role": "user", "content": "Good morning"}]}, {}, timeout=60)
        got = json.loads(r.read())
        check(r.status == 200 and got.get("model") == main and main != beside, f"chat: {r.status} {got}")
        listed = [m["id"] for m in json.loads(a.raw("GET", "/v1/models").read())["data"]]
        check(main in listed and beside in listed, f"the list: {listed}")

    def voices(self):
        a = self.admin
        step("A voice package: its prepared files, under Speech, and apps ask the engine")
        listed = lambda: [m for m in a.api("GET", "/models")["recommended"] if m["makes"] == "Read aloud"]
        wait("the voice package", listed, 20)
        voice = listed()[0]
        check(voice["terms"] is None and not any("A new kind" in m["name"] for m in a.api("GET", "/models")["recommended"]), f"offered: {voice}")
        self.finish(a.api("POST", "/models/download", {"catalog": voice["id"]})["job"])
        before = self.engine()["model"]["id"]
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": voice["id"]})
        self.running(after=t)
        check(self.engine()["model"]["makes"] == "Read aloud", f"engine: {self.engine()['model']}")
        maker = next(m for m in a.api("GET", "/overview")["makers"] if m["job"] == "speak" and m["how"] == "instead")
        check([f["key"] for f in maker["fields"]] == ["instructions", "voice", "response_format"], f"maker: {maker}")
        ask = {"model": maker["id"], "input": "Dinner is ready.", "instructions": "A calm narrator", "voice": "default", "response_format": "wav"}
        for headers in ({"x-halos-patient": "1"}, {}):
            r = a.raw("POST", "/v1/audio/speech", ask, headers)
            sound = r.read()
            check(r.status == 200 and sound[:4] == b"RIFF", f"speech: {r.status} {sound[:120]}")
        r = a.raw("POST", "/v1/audio/speech", {**ask, "response_format": "mp3"}, {"x-halos-patient": "1"})
        said = r.read()
        check(b"gives WAV" in said, f"mp3: {said[:200]}")

        step("A copied voice: kept by halOS for its owner alone, lent to the engine for one answer")
        check(maker["clones"] is True, f"maker: {maker}")
        wav = lambda seconds: base64.b64encode(b"RIFF" + struct.pack("<I", 36 + 32000 * seconds) + b"WAVEfmt " + struct.pack("<IHHIIHH", 16, 1, 1, 16000, 32000, 2, 16) + b"data" + struct.pack("<I", 32000 * seconds) + bytes(32000 * seconds)).decode()
        new = {"name": "Grandma", "words": 'She said "hello".', "allowed": True, "sound": wav(6)}
        for wrong, why in (({"allowed": False}, "permission"), ({"sound": wav(1)}, "short"), ({"sound": wav(31)}, "long"), ({"name": "default"}, "uses that name"), ({"sound": "bm90IHNvdW5k"}, "read")):
            a.api("POST", "/voices", {**new, **wrong}, expect=400)
        kept = a.api("POST", "/voices", new)
        check(kept["seconds"] == 6 and kept["words"] and a.api("GET", "/voices")["voices"] == [kept], f"kept: {kept}")
        r = a.raw("GET", f"/api/voices/{kept['id']}/sound")
        check(r.status == 200 and r.read()[:4] == b"RIFF", f"the recording: {r.status}")
        asked = lambda: json.load(a.raw("GET", "/v1/stand-in/voices"))
        for how, headers, told in ((kept["id"], {"x-halos-patient": "1"}, None), ("grandma", {}, None), (kept["id"], {"x-halos-patient": "1"}, "Slowly")):
            r = a.raw("POST", "/v1/audio/speech", {**{k: v for k, v in ask.items() if k != "instructions"}, "voice": how, **({"instructions": told} if told else {})}, headers)
            check(r.status == 200 and r.read()[:4] == b"RIFF", f"{how}: {r.status}")
            got = asked()
            want = told or json.dumps({"mode": "ultimate", "prompt_text": 'She said "hello".'}, separators=(",", ":"))
            check(got["held"] == 0 and got["asked"][-1] == {"voice": "lent", "instructions": want}, f"lent: {got}")
        # The engine's own addresses for voices, however they are written.
        for path in ("/v1/audio/voices", "/v1/audio/voices/", "/v1/audio/voices/remove", "/v1/x/../audio/voices"):
            r = a.raw("POST", path, {"id": "mine"})
            check(r.status == 404 and b"halOS keeps voices itself" in r.read(), f"{path}: {r.status}")
        # Another admin sees and uses none of it.
        a.api("POST", "/users", {"name": "kim", "password": "a long password for kim", "role": "admin"})
        other = Client(self.base)
        other.api("POST", "/login", {"name": "kim", "password": "a long password for kim"})
        check(other.api("GET", "/voices")["voices"] == [], f"kim: {other.api('GET', '/voices')}")
        for method, path in (("GET", f"/voices/{kept['id']}/sound"), ("DELETE", f"/voices/{kept['id']}")):
            r = other.raw(method, "/api" + path)
            check(r.status == 404, f"kim: {method} {path}: {r.status}")
        for how in (kept["id"], "Grandma"):
            r = other.raw("POST", "/v1/audio/speech", {**ask, "voice": how}, {"x-halos-patient": "1"})
            check(b"no voice of that name" in r.read(), f"kim: {how}")
        a.api("DELETE", "/users/kim")
        a.api("DELETE", f"/voices/{kept['id']}")
        check(a.api("GET", "/voices")["voices"] == [], "removed")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": before})
        self.running(after=t)
        step("The same voice as the second model: chat goes on, and speech goes to it")
        name = self.beside(voice["id"], "Read aloud")
        maker = next(m for m in a.api("GET", "/overview")["makers"] if m["job"] == "speak" and m["engine"] == "halogen")
        check(maker["how"] == "beside" and maker["id"] == voice["id"], f"maker: {maker}")
        mine = a.api("POST", "/voices", new)
        for headers, said, how in (({"x-halos-patient": "1"}, voice["id"], "default"), ({}, name, "default"), ({}, voice["id"], "default"), ({"x-halos-patient": "1"}, voice["id"], mine["id"])):
            # The stand-in refuses a copied voice that it wasn't lent.
            r = a.raw("POST", "/v1/audio/speech", {**ask, "model": said, "voice": how}, headers)
            sound = r.read()
            check(r.status == 200 and sound[:4] == b"RIFF", f"{said}, {how}: {r.status} {sound[:200]}")
        a.api("DELETE", f"/voices/{mine['id']}")
        self.chat_goes_on(name)
        a.api("PUT", "/second", {"model": None})

    def recognition(self):
        a = self.admin
        step("A package that writes down recordings: under Speech, and apps ask the engine")
        listed = lambda: [m for m in a.api("GET", "/models")["recommended"] if m["makes"] == "Transcription"]
        wait("the recognition package", listed, 20)
        model = listed()[0]
        check(model["terms"] is None and not any("A new kind" in m["name"] for m in a.api("GET", "/models")["recommended"]), f"offered: {model}")
        self.finish(a.api("POST", "/models/download", {"catalog": model["id"]})["job"])
        before = self.engine()["model"]["id"]
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": model["id"]})
        self.running(after=t)
        maker = next(m for m in a.api("GET", "/overview")["makers"] if m["job"] == "transcribe" and m["how"] == "instead")
        check(maker["wav"], f"maker: {maker}")
        def recording(name):
            body = (f'--x\r\nContent-Disposition: form-data; name="model"\r\n\r\n{name}\r\n'
                    '--x\r\nContent-Disposition: form-data; name="file"; filename="recording.wav"\r\n\r\n').encode()
            return body + b"RIFF" + bytes(200) + b"\r\n--x--\r\n", "multipart/form-data; boundary=x"
        body, kind = recording(maker["id"])
        r = a.raw("POST", "/v1/audio/transcriptions", body, {"content-type": kind, "x-halos-engine": maker["engine"]})
        said = r.read()
        check(r.status == 200 and b"made-up transcript" in said, f"transcript: {r.status} {said[:200]}")
        body, kind = recording("wenis/cohere-transcribe-2-0")
        r = a.raw("POST", "/v1/audio/transcriptions", body, {"content-type": kind})
        said = r.read()
        check(r.status == 200 and b"made-up transcript" in said, f"app: {r.status} {said[:200]}")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": before})
        self.running(after=t)
        step("As the second model: recordings go to it, and chat goes on")
        name = self.beside(model["id"], "Transcription")
        maker = next(m for m in a.api("GET", "/overview")["makers"] if m["job"] == "transcribe" and m["engine"] == "halogen")
        check(maker["how"] == "beside", f"maker: {maker}")
        for said, headers in ((maker["id"], {"x-halos-engine": "halogen"}), (maker["id"], {}), (name, {})):
            body, kind = recording(said)
            r = a.raw("POST", "/v1/audio/transcriptions", body, {"content-type": kind, **headers})
            got = r.read()
            check(r.status == 200 and b"made-up transcript" in got, f"{said} {headers}: {r.status} {got[:200]}")
        self.chat_goes_on(name)
        a.api("PUT", "/second", {"model": None})

    def threed(self):
        a = self.admin
        step("3D models: the licence first, then the download")
        listed = lambda: {m["name"]: m for m in a.api("GET", "/models")["recommended"] if m["makes"] == "3D models"}
        wait("the 3D packages", lambda: len(listed()) == 3, 30)
        one, views = listed()["Pixal3D"], listed()["Pixal3D, several pictures"]
        a.api("PUT", "/settings", {"hf_token": "hf_test"})
        e = a.api("POST", "/models/download", {"catalog": one["id"]}, expect=428)["error"]
        check("terms" in e, e)
        terms = a.api("GET", "/models/terms?repo=" + one["terms"])
        check("DINOv3" in terms["text"] and "military" in terms["text"] and terms["page"].endswith(one["terms"]), f"terms: {terms}")
        for m in (one, views):
            a.api("POST", "/models/accept", {"repo": "terms:" + m["terms"]})
        a.api("PUT", "/settings", {"hf_token": "hf_stranger"})
        a.api("POST", "/models/download", {"catalog": one["id"]}, expect=(400, 403))
        a.api("PUT", "/settings", {"hf_token": "hf_test"})
        for m in (one, views):
            self.finish(a.api("POST", "/models/download", {"catalog": m["id"]})["job"])
        step("3D models: loaded in place of chat, asked by the page and by an app, and chat brought back")
        makers = lambda: {m["id"]: m for m in a.api("GET", "/overview")["makers"] if m["job"] == "mesh"}
        check(set(makers()) == {one["id"], views["id"]} and not makers()[one["id"]]["loaded"] and makers()[views["id"]]["views"], f"makers: {makers()}")
        before = self.engine()["model"]["id"]
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": one["id"]})
        self.running(after=t)
        m = makers()[one["id"]]
        check(m["loaded"] and m["back"]["id"] == before, f"loaded: {m}")
        check(self.engine()["model"]["makes"] == "3D models", f"engine: {self.engine()['model']}")
        png = b"\x89PNG\r\n\x1a\n" + bytes(64)
        picture = base64.b64encode(png).decode()
        page = {"x-halos-patient": "1", "x-halos-ref": "mesh1"}
        ask = lambda body, headers=page: a.raw("POST", "/v1/3d/generations", body, headers)
        r = ask({"model": one["id"], "image": picture, "options": {"resolution": 512}, "title": "a chair"})
        made = r.read()
        check(r.status == 200 and made.strip()[:4] == b"glTF" and r.headers["Content-Type"] == "application/octet-stream", f"made: {r.status} {made[:200]}")
        kept = [x for x in a.api("GET", "/artifacts")["items"] if x["kind"] == "mesh"]
        check([(x["ending"], x["title"]) for x in kept] == [("glb", "a chair")], f"kept: {kept}")
        r = a.raw("GET", f"/api/artifacts/{kept[0]['id']}/file")
        check(r.headers["Content-Type"] == "model/gltf-binary" and "attachment" in r.headers.get("Content-Disposition", "attachment"), f"the file: {r.headers}")
        for wrong in ({"model": one["id"], "image": base64.b64encode(b"<svg/>").decode()}, {"model": one["id"]}, {"model": one["id"], "image": picture, "program": "x"}, {"model": views["id"], "image": picture}):
            r = ask(wrong)
            said = r.read()
            check(b"error" in said and said.strip()[:4] != b"glTF", f"{wrong.keys()}: {r.status} {said[:200]}")
        key = a.api("POST", "/keys", {"name": "3d app", "kind": "user"})["secret"]
        r = Client(self.base).raw("POST", "/v1/3d/generations", {"image": picture}, {"Authorization": "Bearer " + key})
        check(r.status == 200 and r.read()[:4] == b"glTF", f"an app: {r.status}")
        check(len([x for x in a.api("GET", "/artifacts")["items"] if x["kind"] == "mesh"]) == 1, "what an app makes is not kept")
        # What was made is counted, the app's too, and what was refused at the door isn't.
        made = a.api("GET", "/made?range=7d")
        mesh = next(k for k in made["kinds"] if k["kind"] == "mesh")
        check((mesh["made"], mesh["failed"]) == (2, 0) and mesh["average_s"] > 0 and mesh["kwh"] > 0, f"counted: {made}")
        check(any(p["kind"] == "key" and p["name"] == "3d app" and p["made"] == 1 for p in made["people"]), f"the key: {made['people']}")
        check(kept[0]["took"]["detail"] == "Standard detail" and kept[0]["took"]["seconds"] > 0, f"what it took: {kept}")
        check(a.api("GET", "/made/me")["made"] >= 1, "what you made yourself")
        check("chair" not in json.dumps(made), "what was asked for is in the numbers")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": before})
        self.running(after=t)
        a.api("DELETE", f"/artifacts/{kept[0]['id']}")
        for m in (one, views):
            a.api("DELETE", "/models/" + m["id"])

    def more(self):
        a = self.admin
        repo = lambda r: a.api("GET", f"/models/repo?source=huggingface&repo={r}")
        step("Search, and a repository no engine can run")
        hits = {h["repo"]: h for h in a.api("GET", "/models/search?source=huggingface&q=qwen4")["results"]}
        check(hits["peonist-ai/halogen-qwen4-35b-a3b-ht4"]["runs"] and not hits["Qwen/Qwen4-35B-A3B"]["runs"], f"search: {hits}")
        check({h["family"] for r, h in hits.items() if "35b-a3b" in r.lower()} == {"Qwen4-35B-A3B"}, f"families: {hits}")
        i = repo("Qwen/Qwen4-35B-A3B")
        check(i["engine"] is None and not i["variants"] and i["note"], f"safetensors: {i}")
        i = repo("peonist-ai/halogen-qwen3.8-flash-next")
        check(len(i["variants"]) == 2 and len(i["files"]) >= 13, f"two versions and every page of the file list expected: {[v['name'] for v in i['variants']]}, {len(i['files'])} files")
        # Which version run.sh's model is depends on --model, so ask what is here.
        mine = [m["repo"] for m in a.api("GET", "/models")["installed"]]
        check(any(v["here"] for v in i["variants"]) == (i["repo"] in mine) and not all(v["here"] for v in i["variants"]), f"which version is here: {i['variants']}, {mine}")
        step("A type of model that this llama.cpp can't load yet")
        hit = a.api("GET", "/models/search?source=huggingface&q=dory2")["results"][0]
        check("dory2" in (hit["cant_run"] or ""), f"the search should say so: {hit}")
        v = repo("nvidia/Dory2-4B-GGUF")["variants"][0]
        check("llama.cpp" in (v["cant_run"] or "") and "dory2" in v["cant_run"], f"before the download: {v}")
        check(all(x["cant_run"] is None for x in repo("ggml-org/Qwen4-35B-A3B-GGUF")["variants"]), "nothing is claimed where the type isn't known")
        self.finish(a.api("POST", "/models/download", {"source": "huggingface", "repo": "nvidia/Dory2-4B-GGUF"})["job"])
        here = next(x for x in a.api("GET", "/models")["installed"] if x["repo"] == "nvidia/Dory2-4B-GGUF")
        check("dory2" in (here["cant_run"] or ""), f"and once it is here: {here}")
        a.api("DELETE", f"/models/{here['id']}")
        step("A gated repository, without and with a token")
        gated = "johnlockejrr/Qwen3.8-Flash-Next-HGN"
        body = {"source": "huggingface", "repo": gated}
        r = a.raw("POST", "/api/models/download", body)
        d = json.loads(r.read())
        if r.status < 400:  # refused at once, or as a failed job
            j = wait("the refusal", lambda: (x := self.job(d["job"]))["state"] == "failed" and x, 20)
            check(j["message"], "a failed download needs a message")
        for wrong in ("hf_revoked", "not a token"):
            a.api("PUT", "/settings", {"hf_token": wrong}, expect=400)
        check(not a.api("GET", "/settings")["hf_token_set"], "a token that doesn't work was saved")
        a.api("PUT", "/settings", {"hf_token": "hf_stranger"})
        e = a.api("GET", f"/models/repo?source=huggingface&repo={gated}", expect=(400, 403, 404, 500, 502))["error"]
        check("Accept the terms" in e and "huggingface.co/" + gated in e, f"it should say to accept the terms: {e}")
        a.api("PUT", "/settings", {"hf_token": "hf_test"})
        s = a.raw("GET", "/api/settings").read().decode()
        check(json.loads(s)["hf_account"] == {"name": "tester", "role": "read"} and "hf_test" not in s, f"the token's account, and never the token: {s}")
        self.finish(a.api("POST", "/models/download", body)["job"])
        step("A connection dropped halfway")
        self.fake(fail_every=2)
        before = self.fake()["stats"]["dropped"]
        self.finish(a.api("POST", "/models/download", {"source": "huggingface", "repo": "peonist-ai/halogen-qwen4-35b-a3b-ht5"})["job"])
        check(self.fake(fail_every=0)["stats"]["dropped"] > before, "the stand-in dropped nothing, so this tested nothing")
        step("Two models that share a file")
        check([m["id"] for m in a.api("GET", "/models")["installed"] if m["repo"].endswith("a3b-ht5")] == ["qwen4-35b-a3b-ht5"], "ht5 is one of the engine file's own models")
        before = self.fake()["stats"]["bytes"]
        self.finish(a.api("POST", "/models/download", {"catalog": "qwen4-35b-a3b"})["job"])
        came = (self.fake()["stats"]["bytes"] - before) / 1e6
        check(came < 30, f"{came:.0f} MB came, so the lookup table of 24 MB was downloaded again")
        step("Community makers and the Loom catalog, with their labels")
        made = {m["maker"]: m["models"] for m in a.api("GET", "/models/makers")["makers"]}
        check(made["johnlockejrr"] and not made["Quat3rnion"], f"weights of a Loom program are not a model by themselves: {made}")
        hits = a.api("GET", "/models/search?source=huggingface&q=nemochonk")["results"]
        check({h["repo"].count("abliterated"): h["refusals_removed"] for h in hits} == {0: False, 1: True}, f"labels: {hits}")
        loom = lambda: {m["refusals_removed"]: m for m in a.api("GET", "/models")["recommended"] if m["format"] == "loom" and m["engine"] == "halogen" and not m["repo"].startswith("loom-fun/") and not m["makes"]}
        name = "NemoChonk Nano"
        m = wait("the Loom catalog", lambda: loom().get(True), 20)
        check("Refusals removed" in m["tags"] and m["name"] == name == loom()[False]["name"] and "Refusals removed" not in loom()[False]["tags"], f"loom: {loom()}")
        step("A Loom model is listed once, for both engines that run it")
        listed = a.api("GET", "/models")["recommended"]
        ids = [x["id"] for x in listed]
        check(len(ids) == len(set(ids)), f"listed twice: {ids}")
        port = next(x for x in listed if x["id"] == "loom-qwen3-0.6b")
        check(port["engine"] == "halogen" and port["engines"] == ["halogen", "loom"], f"port: {port}")
        check(loom()[False]["engines"] == ["halogen", "loom"], f"from the catalog: {loom()[False]}")
        step("One download of it runs on either engine, and is deleted for both")
        port = loom()[False]["id"]
        self.finish(a.api("POST", "/models/download", {"catalog": port})["job"])
        state = lambda id_: next(e for e in a.api("GET", "/overview")["engines"] if e["id"] == id_)["state"]
        mine = lambda: [x for x in a.api("GET", "/models")["installed"] if x["id"] == port]
        for engine in ("halogen", "loom"):
            a.api("POST", f"/engines/{engine}/use", {"model": port})
            wait(f"{engine} to run it", lambda: state(engine) == "running", 90)
            here = mine()
            check(len(here) == 1 and here[0]["in_use"] and here[0]["engines"][0] == engine, f"on {engine}: {here}")
        a.api("DELETE", "/models/" + port, expect=409)
        # The catalog package was added to Halogen. The ones Halogen borrows still need their preset.
        step("A package of the Loom engine starts on Halogen with a preset named, also one the user picks")
        small = "loom-qwen3-0.6b"
        self.finish(a.api("POST", "/models/download", {"catalog": small})["job"])
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": small})
        self.running(after=t)
        page = lambda: a.api("GET", "/engines/halogen")
        offered = next(s for s in page()["settings"] if s["key"] == "HALOGEN_LOOM_PRESET")
        labels = [c["label"] for c in offered["choices"]]
        check(offered["kind"] == "choice" and offered["default"] == "chat" and [c["value"] for c in offered["choices"]] == ["chat", "chat-16gb", "chat-r9700"], f"presets: {offered}")
        check(labels == ["chat (recommended)", "chat-16gb: other hardware", "chat-r9700: other hardware"], f"labels: {labels}")
        check("conversations up to 131,072 tokens, 8 requests at once" in offered["help"], f"in plain words: {offered['help']}")
        for chosen, context in (("chat-16gb", 40960), ("", 131072)):
            t = int(time.time())
            a.api("PUT", "/engines/halogen/config", {**page()["config"], "values": {"HALOGEN_LOOM_PRESET": chosen}})
            self.running(after=t)
            got, values = self.engine()["context"], page()["config"]["values"]
            check(got == context and values.get("HALOGEN_LOOM_PRESET", "") == chosen, f"with {chosen or 'the recommended one'}: {got} {values}")
        a.api("POST", "/engines/halogen/use", {"model": port})
        self.running()
        a.api("DELETE", "/models/" + small)
        a.api("POST", "/engines/halogen/use", {"model": self.model["id"]})
        self.running()
        a.api("DELETE", "/models/" + port)
        check(not mine(), f"still here: {mine()}")
        step("A model without refusals waits until somebody accepts the warning")
        accept = lambda repo: a.api("POST", "/models/accept", {"repo": repo})
        e = a.api("POST", "/models/download", {"catalog": m["id"]}, expect=428)["error"]
        check("Accept the warning" in e, e)
        a.api("POST", "/models/download", {"source": "huggingface", "repo": "Quat3rnion/NemoChonk-abliterated-Halogen-Loom"}, expect=428)
        for r in ("johnlockejrr/Quiet-Flash-HGN", "johnlockejrr/Titled-Flash-HGN"):
            check(repo(r)["refusals_removed"], f"{r} says so in its tags or its title")
        check(not repo("johnlockejrr/Sample-1-HGN")["refusals_removed"], "a card's text that names another model doesn't count")
        quiet = {"source": "huggingface", "repo": "johnlockejrr/Quiet-Flash-HGN"}
        j = a.api("POST", "/models/download", quiet)["job"]
        j = wait("the refusal", lambda: (x := self.job(j))["state"] == "failed" and x, 20)
        check("Accept the warning" in j["message"], f"its tags were not looked at: {j}")
        accept(quiet["repo"])
        self.finish(a.api("POST", "/models/download", quiet)["job"])
        x = next(x for x in a.api("GET", "/models")["installed"] if x["repo"] == quiet["repo"])
        check(x["family"] == "Qwen3.8-Flash-Next" and all(v["here"] for v in repo(quiet["repo"])["variants"]), f"its family, and that it is here: {x}")
        check(self.job(j["id"])["repo"] == quiet["repo"], "a download names its repository")
        check(x["name"] == "Quiet-Flash-HGN" and x["refusals_removed"] and x["accepted"]["by"] == "halos_admin", f"installed: {x}")
        accept(m["repo"])
        self.finish(a.api("POST", "/models/download", {"catalog": m["id"]})["job"])
        check(loom()[True]["state"] == "installed", "the Loom program is not installed")
        before = self.engine()["model"]["id"]
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": m["id"]})
        self.running(after=t)
        e = self.engine()
        check(e["model"]["name"] == name and e["model"]["refusals_removed"] and e["model"]["accepted"] and e["model_name"].endswith("abliterated"), f"engine: {e}")
        # A Loom package's replies don't say how fast they were, so halOS times them.
        wait("the test to start", lambda: a.raw("POST", "/api/speed", {}).status == 200, 20)
        s = wait("its result", lambda: (lambda s: s["step"] is None and s)(a.api("GET", "/speed")), 90)
        r = s["results"][0]
        check(not s["error"] and r["timed"] and r["read_tps"] > 0 and r["write_tps"] > 0 and r["read_tokens"] > 1000, f"speed: {s}")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": before})
        self.running(after=t)
        step("Packages that make audio: converted here, their terms first, and used like any model")
        sounds = lambda: {m["makes"]: m for m in a.api("GET", "/models")["recommended"] if m["makes"] in ("Music", "Sound effects")}
        wait("the sound packages", lambda: len(sounds()) == 2, 20)
        song, effect = sounds()["Music"], sounds()["Sound effects"]
        check(song["terms"] == "ACE-Music/ACE-Music-V1-Flash" and effect["terms"] is None, f"terms: {sounds()}")
        check(not a.api("GET", "/models")["recommended"][0]["makes"], "a model for text should come first")
        e = a.api("POST", "/models/download", {"catalog": song["id"]}, expect=428)["error"]
        check("terms" in e, e)
        terms = a.api("GET", "/models/terms?repo=" + song["terms"])
        check("Community License" in terms["text"] and terms["url"].endswith("/LICENSE"), f"terms: {terms}")
        a.api("GET", "/models/terms?repo=OpenMOSS-Team/MOSS-SoundEffect-v2.0", expect=404)
        a.api("POST", "/models/accept", {"repo": "terms:" + song["terms"]})
        check(sounds()["Music"]["terms"] is None, "the terms were accepted")
        for m in (song, effect):
            self.finish(a.api("POST", "/models/download", {"catalog": m["id"]})["job"])
        here = {x["makes"]: x for x in a.api("GET", "/models")["installed"] if x["makes"]}
        check(len(here) == 2, f"installed: {here}")
        before = self.engine()["model"]["id"]
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": effect["id"]})
        self.running(after=t)
        check(self.engine()["model"]["makes"] == "Sound effects", f"engine: {self.engine()['model']}")
        asked = lambda: next(x for x in a.api("GET", "/usage")["rows"] if x["id"] == "halos_admin")["requests"]
        count = asked()
        r = a.raw("POST", "/v1/audio/speech", {"input": "rain on a tin roof", "seconds": 2, "response_format": "wav"})
        sound = r.read()
        check(r.status == 200 and sound[:4] == b"RIFF" and len(sound) > 30000, f"speech: {r.status} {sound[:80]}")
        a.api("POST", "/speed", {}, expect=409)
        check(asked() == count + 1, "the request was not counted")
        step("halOS's page asks a package as it asks audio.cpp, and gets the same kind of answer")
        served = self.engine()["model_name"]
        listed = [m for m in a.api("GET", "/overview")["audio"] if m.get("engine")]
        check([m["makes"] for m in listed] == ["Sound effects"], f"the overview: {listed}")
        for name in (listed[0]["id"], served):
            ask = {"model": name, "input": "rain on a tin roof", "options": {"duration_sec": 2, "num_steps": 50, "negative_prompt": "voices"}}
            r = a.raw("POST", "/v1/audio/speech", ask)
            sound = r.read()
            check(r.status == 200 and sound[:4] == b"RIFF" and len(sound) == 44 + 2 * 2 * 8000, f"options: {r.status} {len(sound)} {sound[:120]}")
        check(asked() == count + 3, "the requests were not counted")
        found = self.self_test(sleep=False, sound=True)
        check(found["Music and sounds"]["result"] == "works" and found["Chat"]["result"] == "skipped", f"with a sound model chosen: {found}")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": before})
        self.running(after=t)
        self.threed()
        self.voices()
        self.recognition()
        step("The self-test swaps a sound model in, and the user's back out")
        config = a.api("GET", "/engines/halogen")["config"]
        check(a.api("GET", "/self-test")["swap_for_sound"], "no sound model to swap in")
        found = self.self_test(sleep=False, sound=False)
        check(found["Music and sounds"]["result"] == "skipped" and "Back as before" not in found, f"left out: {found}")
        found = self.self_test(sleep=True, sound=True)
        check(all(found[t]["result"] == "works" for t in ("Chat", "Sleep and wake", "Music and sounds", "Back as before")), f"with sound: {found}")
        check(self.engine()["state"] == "running" and self.engine()["model"]["id"] == before, f"the user's model: {self.engine()}")
        check(a.api("GET", "/engines/halogen")["config"] == config, "the settings changed")
        step("The audio extra: its terms first, then sounds beside the chat model")
        extra = lambda: {m["makes"]: m for m in a.api("GET", "/audio")["models"] if m["makes"] in ("Music", "Sound effects")}
        song, effect = extra()["Music"], extra()["Sound effects"]
        check(song["state"] == effect["state"] == "available" and not effect["terms"], f"audio: {extra()}")
        ask = {"model": effect["id"], "input": "rain on a tin roof", "options": {"duration_sec": 2}}
        check(a.raw("POST", "/v1/audio/speech", ask).status == 404, "a model that isn't downloaded")
        # The package of the same model has the same terms, so they may be accepted already.
        if song["terms"]:
            a.api("POST", f"/audio/{song['id']}/download", {}, expect=409)
            a.api("POST", "/models/accept", {"repo": "terms:" + song["terms"]})
        for m in (song, effect):
            self.finish(a.api("POST", f"/audio/{m['id']}/download", {})["job"])
        check(all(m["state"] == "installed" for m in extra().values()), f"audio: {extra()}")
        check(len(a.api("GET", "/overview")["audio"]) == 2, "the overview")
        count = asked()
        r = a.raw("POST", "/v1/audio/speech", ask)
        sound = r.read()
        check(r.status == 200 and sound[:4] == b"RIFF" and len(sound) > 30000, f"speech: {r.status} {sound[:80]}")
        check(asked() == count + 1, "the request was not counted")
        check(a.api("GET", "/audio/progress") == {"making": None, "waiting": False}, "nothing is being made")
        check(a.raw("POST", "/v1/audio/speech", {**ask, "options": {"abc_file": "/etc/passwd"}}).status == 400, "only known options")
        check(self.engine()["state"] == "running" and self.engine()["model"]["id"] == before, f"the chat model: {self.engine()}")
        check(a.api("GET", "/self-test")["swap_for_sound"] is None, "nothing has to be swapped")
        found = self.self_test(sleep=False, sound=False)
        check(found["Music and sounds"]["result"] == "works" and "beside" in found["Music and sounds"]["text"], f"beside: {found}")
        for m in (song, effect):
            a.api("DELETE", f"/audio/{m['id']}")
        check(all(m["state"] == "available" for m in extra().values()), f"deleted: {extra()}")
        step("Speech: text read aloud, and recordings written down")
        speech = lambda: {m["id"]: m for m in a.api("GET", "/audio")["models"] if m["makes"] in ("Read aloud", "Transcription")}
        voices, words = speech()["supertonic-3"], speech()["parakeet-tdt-0.6b-v3"]
        check(voices["terms"] == "Supertone/supertonic-3" and not words["terms"], f"speech: {speech()}")
        a.api("POST", f"/audio/{voices['id']}/download", {}, expect=409)
        check("stand-in" in a.api("GET", f"/models/terms?repo={voices['terms']}")["text"], "the terms")
        a.api("POST", "/models/accept", {"repo": "terms:" + voices["terms"]})
        for m in (voices, words):
            self.finish(a.api("POST", f"/audio/{m['id']}/download", {})["job"])
        count = asked()
        r = a.raw("POST", "/v1/audio/speech", {"model": voices["id"], "input": "Dinner is ready.", "voice": "nova"})
        check(r.status == 200 and r.headers["content-type"] == "audio/mpeg" and r.read()[:3] == b"ID3", f"mp3: {r.status}")
        r = a.raw("POST", "/v1/audio/speech", {"model": voices["id"], "input": "Dinner is ready.", "response_format": "wav"})
        spoken = r.read()
        check(r.status == 200 and spoken[:4] == b"RIFF", f"wav: {r.status}")

        def written(model, sound, **fields):
            edge = "halos-test"
            parts = [(f'name="{k}"', str(v).encode()) for k, v in {"model": model, **fields}.items()]
            parts.append(('name="file"; filename="meeting.wav"', sound))
            body = b"".join(f"--{edge}\r\nContent-Disposition: form-data; {n}\r\n\r\n".encode() + v + b"\r\n" for n, v in parts)
            return a.raw("POST", "/v1/audio/transcriptions", body + f"--{edge}--\r\n".encode(), {"content-type": f"multipart/form-data; boundary={edge}"})

        r = written(words["id"], spoken, language="de")
        heard = json.loads(r.read())
        check(r.status == 200 and words["id"] in heard["text"] and "Language: de" in heard["text"], f"written: {r.status} {heard}")
        r = written(words["id"], spoken, response_format="text")
        check(r.status == 200 and r.headers["content-type"].startswith("text/plain"), f"as text: {r.status}")
        check(asked() == count + 4, "speech was not counted")
        check(written(words["id"], b"not a sound at all").status == 400, "a file that is no sound")
        check(written(voices["id"], spoken).status == 400, "a voice doesn't write")
        made = [(x["kind"], x["ending"], x["title"]) for x in a.api("GET", "/artifacts")["items"]]
        for one in (("speech", "mp3", "Dinner is ready."), ("speech", "wav", "Dinner is ready."), ("document", "md", "meeting.wav")):
            check(one in made, f"kept: {made}")
        r = a.raw("POST", "/v1/audio/speech", {"model": words["id"], "input": "a"})
        check(r.status == 400, f"a writer doesn't speak: {r.status}")
        for m in (voices, words):
            a.api("DELETE", f"/audio/{m['id']}")
        step("Small models on the NPU, asked from halOS's page")
        config = a.api("GET", "/engines/halogen")["config"]
        helpers = ["qwen3-tts-0.6b-customvoice", "qwen3-asr-0.6b", "flux2-klein-4b"]
        for m in helpers:
            self.finish(a.api("POST", "/models/download", {"catalog": m})["job"])
        t = int(time.time())
        a.api("PUT", "/engines/halogen/config", {**config, "mode": "both", "npu_models": helpers})
        self.running(after=t)
        offered = {m["id"]: m for m in a.api("GET", "/overview")["makers"] if m["how"] == "npu"}
        check([offered[m]["job"] for m in helpers] == ["speak", "transcribe", "pictures"], f"offered: {offered}")
        page = lambda ref: {"x-halos-engine": "halogen", "x-halos-ref": ref}
        count = asked()
        r = a.raw("POST", "/v1/audio/speech", {"model": helpers[0], "input": "Good morning.", "voice": "ryan"}, page("npuspeech"))
        spoken = r.read()
        check(r.status == 200 and spoken[:4] == b"RIFF", f"speech: {r.status} {spoken[:200]}")
        body = b"".join(f"--x\r\nContent-Disposition: form-data; {n}\r\n\r\n".encode() + v + b"\r\n" for n, v in (('name="model"', helpers[1].encode()), ('name="file"; filename="note.wav"', spoken)))
        r = a.raw("POST", "/v1/audio/transcriptions", body + b"--x--\r\n", {**page("npuwords"), "content-type": "multipart/form-data; boundary=x"})
        heard = json.loads(r.read())
        check("made-up transcript" in heard.get("text", ""), f"written: {r.status} {heard}")
        r = a.raw("POST", "/v1/images/generations", {"model": helpers[2], "prompt": "a small boat", "n": 2}, page("npupicture"))
        drawn = json.loads(r.read())
        check(len(drawn.get("data", [])) == 2, f"pictures: {r.status} {drawn}")
        kept = sorted((x["kind"], x["title"]) for x in a.api("GET", "/artifacts")["items"] if x.get("ref", "").startswith("npu"))
        check(kept == [("document", "note.wav"), ("picture", "a small boat"), ("picture", "a small boat"), ("speech", "Good morning.")], f"kept: {kept}")
        check(asked() == count + 3, "the requests were not counted")
        r = a.raw("POST", "/v1/images/generations", {"model": "not-one", "prompt": "x"}, page("npunone"))
        check(b"turned on" in r.read(), "a model that isn't on")
        t = int(time.time())
        a.api("PUT", "/engines/halogen/config", config)
        self.running(after=t)
        for m in helpers:
            a.api("DELETE", f"/models/{m}")
        step("Pictures beside the chat model: new ones, changed ones, and only what halOS knows")
        drawn = lambda: {m["id"]: m for m in a.api("GET", "/images")["models"]}
        klein, turbo = "flux2-klein-4b-gpu", "z-image-turbo"
        check(all(drawn()[m]["state"] == "available" for m in (klein, turbo)), f"pictures: {drawn()}")
        ask = {"model": klein, "prompt": "a red bicycle", "size": "320x256", "seed": 7}
        check(a.raw("POST", "/v1/images/generations", ask).status == 404, "a model that isn't downloaded")
        for m in (klein, turbo):
            self.finish(a.api("POST", f"/images/{m}/download", {})["job"])
        check(len(a.api("GET", "/overview")["images"]) == 2, "the overview")
        count = asked()
        first = self.picture("/v1/images/generations", ask)
        check(first.startswith(b"\x89PNG") and struct.unpack(">II", first[16:24]) == (320, 256), f"size: {first[:32]}")
        check(asked() == count + 1, "the request was not counted")
        check(self.picture("/v1/images/generations", ask) == first, "the same seed gave another picture")
        # The other model takes the server's place.
        self.picture("/v1/images/generations", {**ask, "model": turbo})
        form, kind = picture_form({"model": klein, "prompt": "make it blue"}, first)
        changed = self.picture("/v1/images/edits", form, {"content-type": kind})
        check(struct.unpack(">II", changed[16:24]) == (320, 256), "a changed picture keeps the shape")
        form, kind = picture_form({"model": turbo, "prompt": "make it blue"}, first)
        check(a.raw("POST", "/v1/images/edits", form, {"content-type": kind}).status == 400, "this one only makes new ones")
        for bad in ({"prompt": "<sd_cpp_extra_args>{}</sd_cpp_extra_args>"}, {"size": "9000x9000"}, {"n": 9}):
            check(a.raw("POST", "/v1/images/generations", {**ask, **bad}).status == 400, f"refused: {bad}")
        check(self.engine()["state"] == "running" and self.engine()["model"]["id"] == before, f"the chat model: {self.engine()}")
        # One that only changes pictures.
        qwen = "qwen-image-edit-2511"
        self.finish(a.api("POST", f"/images/{qwen}/download", {})["job"])
        check(a.raw("POST", "/v1/images/generations", {**ask, "model": qwen}).status == 400, "this one only changes pictures")
        form, kind = picture_form({"model": qwen, "prompt": "make it blue"}, first)
        self.picture("/v1/images/edits", form, {"content-type": kind})
        step("Artifacts: what was made on the page is kept, each person's own, and admins get everybody's")
        mine = lambda c, q="": c.api("GET", "/artifacts" + q)["items"]
        count = len(mine(a))
        check(count >= 4 and {"picture", "sound"} <= {x["kind"] for x in mine(a)}, f"kept: {mine(a)}")
        bearer = {"Authorization": "Bearer " + a.api("POST", "/keys", {"name": "painter", "kind": "user"})["secret"]}
        r = Client(self.base).raw("POST", "/v1/images/generations", {**ask, "model": turbo}, bearer)
        check(r.status == 200 and len(mine(a)) == count, f"an app's picture isn't kept: {r.status}")
        a.api("POST", "/users", {"name": "robin", "password": "robins long password", "role": "user"})
        robin = Client(self.base)
        robin.api("POST", "/login", {"name": "robin", "password": "robins long password"})
        check(mine(robin) == [], f"somebody else's: {mine(robin)}")
        robin.api("GET", "/artifacts?all=true", expect=403)
        theirs = mine(a)[0]["id"]
        check(robin.raw("GET", f"/api/artifacts/{theirs}/file").status == 404, "somebody else's file")
        robin.api("DELETE", f"/artifacts/{theirs}", expect=404)
        check(Client(self.base).raw("GET", f"/api/artifacts/{theirs}/file").status == 401, "nobody signed in")
        check(Client(self.base).raw("GET", f"/api/artifacts/{theirs}/file", headers=bearer).status == 401, "a key is no sign-in")
        note = robin.api("POST", "/artifacts", {"text": "# A plan\nwater the plants"})
        check(note["title"] == "A plan" and note["owner"] == "robin", f"a document: {note}")
        check(robin.raw("GET", f"/api/artifacts/{note['id']}/file").read().endswith(b"water the plants"), "their own file")
        kept = [robin.raw("GET", p).headers["Cache-Control"] for p in (f"/api/artifacts/{note['id']}/file", "/api/artifacts")]
        check(kept == ["no-store"] * 2, f"a browser would keep somebody's own: {kept}")
        r = robin.raw("GET", f"/api/artifacts/{note['id']}/file", headers={"Range": "bytes=2-5"})
        check(r.status == 206 and r.read() == b"A pl", f"a part of a file: {r.status}")
        check(a.raw("GET", f"/api/artifacts/{note['id']}/file").status == 200, "an admin gets everybody's")
        check(len(mine(a, "?all=true")) == count + 1 and len(mine(a)) == count, "everybody's, for an admin")
        a.api("DELETE", f"/artifacts/{theirs}")
        check(len(mine(a)) == count - 1, "deleted")
        a.api("DELETE", "/users/robin")
        check(len(mine(a, "?all=true")) == count - 1, "a removed user leaves nothing behind")
        step("The self-test starts the other engines too, makes a picture, and comes back")
        self.finish(a.api("POST", "/models/download", {"source": "huggingface", "repo": "ggml-org/Qwen4-35B-A3B-GGUF"})["job"])
        gguf = next(m["id"] for m in a.api("GET", "/models")["installed"] if m["engine"] == "llama")
        check("llama.cpp" not in a.api("GET", "/self-test")["other_engines"], "its engine isn't downloaded, and the test downloads nothing")
        # Using it once downloads it.
        for engine, model in (("llama", gguf), ("halogen", before)):
            t = int(time.time())
            a.api("POST", f"/engines/{engine}/use", {"model": model})
            wait(f"{engine} to run", lambda: any(x["id"] == engine and x["state"] == "running" for x in a.api("GET", "/overview")["engines"]), 90)
        check("llama.cpp" in a.api("GET", "/self-test")["other_engines"], "llama.cpp has a model")
        config = a.api("GET", "/engines/halogen")["config"]
        found = self.self_test(sleep=False, sound=False, engines=True)
        llama = next(c for t, c in found.items() if t.startswith("Engine: llama.cpp "))
        check(llama["result"] == "works" and "tokens a second" in llama["text"], f"llama.cpp: {llama}")
        check(all(found[t]["result"] == "works" for t in ("Chat", "Pictures", "Back as before")), f"all engines: {found}")
        check(sum(t == "Back as before" for t in found) == 1 and self.engine()["state"] == "running" and self.engine()["model"]["id"] == before, f"the user's model: {self.engine()}")
        check(a.api("GET", "/engines/halogen")["config"] == config, "the settings changed")
        a.api("DELETE", f"/models/{gguf}")
        for m in (klein, turbo, qwen):
            a.api("DELETE", f"/images/{m}")
        check(all(m["state"] == "available" for m in drawn().values()), f"deleted: {drawn()}")
        step("A newer version of a model: offered only when its files changed, and back again")
        row = lambda: next(m for m in a.api("GET", "/models")["installed"] if m["repo"] == gated)
        look = lambda **o: (self.fake(**o), a.api("POST", "/models/check"), row())[2]
        first = look()
        check(first["update"] is None and first["previous"] is None, f"nothing is newer: {first}")
        check(look(touch=gated)["update"] is None, "a new description isn't a newer model")
        a.api("POST", f"/models/{first['id']}/update", {}, expect=404)
        new = look(publish=gated)
        check(0 < new["update"]["download"] < new["size"] / 2, f"only the changed file should download: {new}")
        check(any(x["id"].startswith("model-") for x in a.api("GET", "/overview")["alerts"]), "the bell should tell")
        self.finish(a.api("POST", f"/models/{first['id']}/update", {})["job"])
        check((m := row())["update"] is None and 0 <= m["previous"] - new["update"]["download"] < 100 and m["size"] == first["size"], f"the new one, with the old one kept: {m}")
        a.api("POST", f"/models/{first['id']}/back")
        check((m := row())["update"] and m["previous"] is None, f"it should be offered again: {m}")
        step("Update the model the engine runs with: it goes on until the restart")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": first["id"]})
        self.running(after=t)
        d = a.api("GET", "/engines/halogen")
        s = next(s for s in d["settings"] if s["key"] == "HALOGEN_CTX")
        check(s["max"] == 1048576 and s["choices"][-1]["value"] == "1048576" and s["note"]["above"] == 262144, f"a model of this family can be stretched: {s}")
        t = int(time.time())
        a.api("PUT", "/engines/halogen/config", {**d["config"], "values": {"HALOGEN_CTX": "1048576"}})
        self.running(after=t)
        check("HALOGEN_ROPE_YARN=4" in a.api("GET", "/engines/halogen/command")["text"].replace("'", ""), "a million tokens need YaRN here")
        later = self.finish(a.api("POST", f"/models/{first['id']}/update", {"at": int(time.time()) + 3600})["job"])
        check(later["done"] == later["total"] and self.engine()["state"] == "running", "the engine should still run")
        u = lambda: next(u for u in a.api("GET", "/updates")["items"] if u["id"] == "halogen")
        check(u()["restart_at"], "the restart should wait")
        # Starts are told apart by their second.
        wait("the next second", lambda: time.time() >= self.engine()["since"] + 1, 10, every=0.1)
        a.api("DELETE", f"/models/{first['id']}/previous", expect=409)
        a.api("POST", "/updates/halogen/cancel")
        t = int(time.time())
        a.api("POST", "/engines/halogen/restart")
        self.running(after=t)
        a.api("DELETE", f"/models/{first['id']}/previous")
        check(row()["previous"] is None, "the earlier version is gone")
        look(publish=gated)
        t = int(time.time())
        self.finish(a.api("POST", f"/models/{first['id']}/update", {})["job"])
        self.running(after=t)
        t = int(time.time())
        a.api("POST", f"/models/{first['id']}/back")
        self.running(after=t)
        step("Stop an update halfway: the version that is here stays")
        self.fake(rate=2_000_000)
        look()
        job = a.api("POST", f"/models/{first['id']}/update", {})["job"]
        wait("progress", lambda: self.job(job)["done"] > 0, 20)
        a.api("DELETE", f"/models/{first['id']}", expect=409)
        a.api("POST", f"/jobs/{job}/cancel")
        wait("the end", lambda: self.job(job)["state"] == "cancelled", 10)
        self.fake(rate=0)
        check((m := row())["size"] == first["size"] and m["in_use"] and m["update"], f"it should be as before: {m}")
        step("After an update halOS tests the model again, and offers to go back when it does worse")
        told = lambda: a.api("GET", "/overview")["update_check"]
        over = lambda: (c := told()) and c["state"] in ("same", "worse", "unknown") and c
        worse = WORSE
        later = lambda: a.api("GET", "/overview")["alerts"]
        for slow in (False, True):
            self.running()
            wait("the next second", lambda: time.time() >= self.engine()["since"] + 1, 10, every=0.1)
            look(publish=gated)
            # The new files are put in place while the engine goes on with the old ones.
            self.finish(a.api("POST", f"/models/{first['id']}/update", {"at": int(time.time()) + 3600})["job"])
            a.api("POST", "/updates/halogen/cancel")
            check(told() is None, f"nothing to say before the new one runs: {told()}")
            if slow:
                open(worse, "w").close()
            wait("the next second", lambda: time.time() >= self.engine()["since"] + 1, 10, every=0.1)
            a.api("POST", "/engines/halogen/restart")
            c = wait("the check", over, 120)
            rows = {r["label"]: r for r in c["rows"]}
            alerted = any(x["id"].startswith("update-check-") for x in later())
            if slow:
                check(c["state"] == "worse" and c["back_to"] and alerted, f"it should be pointed out: {c}")
                check(rows["Writing"]["worse"] and rows["Test questions right"]["now"] == 0, f"{rows}")
                a.api("POST", "/update-check", {"back": True})
                check((m := row())["update"] and m["previous"] is None, f"the version before is back: {m}")
                os.remove(worse)
            else:
                check(c["state"] == "same" and not alerted and rows["Test questions right"]["now"] == 8, f"nothing changed: {c}")
                a.api("POST", "/update-check", {"back": False})
                check((m := row())["previous"] is not None, f"the update is kept: {m}")
            check(told() is None, f"answered: {told()}")
        a.api("POST", "/update-check", {"back": False}, expect=404)
        self.running()
        step("An update that doesn't start is taken back by itself")
        look(**{"break": gated})
        self.finish(a.api("POST", f"/models/{first['id']}/update", {})["job"])
        told = lambda: next((x for x in a.api("GET", "/overview")["alerts"] if x["id"].startswith("model-failed-")), None)
        alert = wait("the way back", lambda: self.engine()["state"] == "running" and told(), 60)
        check("prepare failed" in alert["text"], f"it should say why: {alert}")
        check((m := row())["previous"] is None and "prepare failed" in m["update"]["failed"], f"the version before, and the newer one marked: {m}")
        check(not any(x["id"].startswith(f"model-{first['id']}") for x in a.api("GET", "/overview")["alerts"]), "the bell shouldn't offer it again")
        look(publish=gated)
        check(row()["update"]["failed"] is None, "yet another version is offered as usual")
        t = int(time.time())
        a.api("POST", "/engines/halogen/use", {"model": before})
        self.running(after=t)
        step("Create a recovery key")
        asks = lambda: any(x["id"] == "recovery-key" for x in a.api("GET", "/overview")["alerts"])
        check(a.api("GET", "/recovery-key")["made"] is False and asks(), "halOS should ask for one")
        check(len(a.api("POST", "/recovery-key", {})["key"]) == 71, "it isn't 8 groups of 8 letters")
        check(a.api("GET", "/recovery-key")["made"] is True and not asks(), "it still asks for one")
        a.api("POST", "/recovery-key", {}, expect=403)
        a.api("POST", "/recovery-key", {"password": "not the password"}, expect=403)
        check(len(a.api("POST", "/recovery-key", {"password": PASSWORD})["key"]) == 71, "the password should replace it")
        step("Save the settings in a file, change them, and put them back")
        a.api("POST", "/backup", {"password": "short"}, expect=400)
        saved = a.api("POST", "/backup", {"password": "backup password"})
        d = a.api("GET", "/engines/halogen")
        users = [u["name"] for u in a.api("GET", "/users")]
        a.api("POST", "/users", {"name": "later", "password": "long enough", "role": "user"})
        a.api("PUT", "/engines/halogen/config", {**d["config"], "extra": {"HALOGEN_LATER": "1"}})
        a.api("POST", "/backup/restore", {"password": "not the password", "file": saved}, expect=400)
        a.api("POST", "/backup/restore", {"password": "backup password", "file": {"some": "file"}}, expect=400)
        t = int(time.time())
        r = a.api("POST", "/backup/restore", {"password": "backup password", "file": saved})
        check(r["missing"] == [], f"every model is still here: {r}")
        check([u["name"] for u in a.api("GET", "/users")] == users, "the users should be as before")
        check(a.api("GET", "/engines/halogen")["config"] == d["config"], "the engine's settings should be as before")
        self.running(after=t)
        self.saved = saved
        step("Delete a model")
        gone = next(m for m in a.api("GET", "/models")["installed"] if m["repo"] == gated)
        a.api("DELETE", f"/models/{gone['id']}")
        check(gone["id"] not in [m["id"] for m in a.api("GET", "/models")["installed"]], "it is still listed")
        step("A setting the engine refuses: the model starts the way it last worked")
        d = a.api("GET", "/engines/halogen")
        mine = d["config"]["model"]
        nonsense = {**d["config"]["extra"], "HALOGEN_AGENT_GUARD": "nonsense"}
        bad = {**d["config"], "extra": nonsense}
        told = lambda: a.api("GET", "/overview")["failed_start"]
        t = int(time.time())
        a.api("PUT", "/engines/halogen/config", bad)
        r = wait("the way back", lambda: self.engine()["state"] == "running" and told(), 60)
        check(r["outcome"] == "same_model" and r["model"] == mine and "AGENT_GUARD" in r["why"], f"it should say what it did: {r}")
        check(any(c["label"] == "HALOGEN_AGENT_GUARD" and c["tried"] == "nonsense" and c["worked"] == "not set" for c in r["changes"]), f"and what differs: {r['changes']}")
        check(a.api("GET", "/engines/halogen")["config"] == d["config"], "with the settings it ran with")
        check(any(x["id"] == f"failed-start-{r['at']}" for x in a.api("GET", "/overview")["alerts"]), "the bell should tell")
        step("Try again starts what failed, and says so again")
        a.api("POST", "/failed-start/retry")
        check(told() is None, "what was said is old news while it is tried")
        r = wait("the way back", lambda: self.engine()["state"] == "running" and told(), 60)
        check(r["outcome"] == "same_model" and any(c["tried"] == "nonsense" for c in r["changes"]), f"it was the same settings: {r}")
        a.api("POST", "/failed-start/dismiss")
        check(told() is None, "seen is seen")
        a.api("POST", "/failed-start/retry", expect=404)

        def use(model):
            t = int(time.time())
            a.api("POST", "/engines/halogen/use", {"model": model})
            self.running(after=t)
            return a.api("GET", "/engines/halogen")["config"]

        def configure(config):
            t = int(time.time())
            a.api("PUT", "/engines/halogen/config", config)
            self.running(after=t)

        step("Each model keeps its own settings")
        other = "qwen4-35b-a3b"
        theirs = use(other)
        check(theirs["model"] == other, f"{theirs}")
        theirs = {**theirs, "values": {**theirs["values"], "HALOGEN_CTX": "65536"}}
        configure(theirs)
        check(use(mine) == d["config"], "the first model's settings come back with it")
        check(use(other) == theirs, "and the other's with that one")
        use(mine)

        step("Setups saved under a name")
        long = {**d["config"], "values": {**d["config"]["values"], "HALOGEN_CTX": "131072"}}
        a.api("POST", "/engines/halogen/saves", {"name": " Long talks ", "config": long})
        a.api("POST", "/engines/halogen/saves", {"name": "Short", "config": d["config"]})
        a.api("POST", "/engines/halogen/saves", {"name": "", "config": long}, expect=400)
        a.api("POST", "/engines/halogen/saves", {"name": "x" * 61, "config": long}, expect=400)
        a.api("POST", "/engines/halogen/saves", {"name": "long TALKS", "config": long})
        got = a.api("GET", "/engines/halogen")
        saves = got["remembered"]["saves"]
        check([x["name"] for x in saves] == ["long TALKS", "Short"], f"one of each name: {saves}")
        check(saves[0]["config"] == long and saves[0]["verdict"], f"{saves[0]}")
        check(got["remembered"]["worked"]["config"] == d["config"] and got["recommended"]["model"] == mine, f"{got['remembered']}")
        check(a.api("GET", "/engines/halogen")["config"] == d["config"], "saving changes nothing that runs")
        for x in saves:
            a.api("DELETE", f"/engines/halogen/saves/{x['id']}")
        a.api("DELETE", f"/engines/halogen/saves/{saves[0]['id']}", expect=404)
        check(a.api("GET", "/engines/halogen")["remembered"]["saves"] == [], "deleted")

        step("A new model that doesn't start gives way to the one before")
        never = "qwen4-35b-a3b-ht5"
        new = {**d["config"], "model": never, "values": {}, "extra": nonsense}
        t = int(time.time())
        a.api("PUT", "/engines/halogen/config", new)
        r = wait("the model before", lambda: self.engine()["state"] == "running" and told(), 90)
        check(r["outcome"] == "model_before" and r["model"] == never and r["running"]["model"] == mine, f"{r}")
        check(a.api("GET", "/engines/halogen")["config"] == d["config"], "with its own settings")

        step("With the engine stopped, a start that fails changes nothing")
        a.api("POST", "/engines/halogen/stop")
        a.api("PUT", "/engines/halogen/config", new)
        a.api("POST", "/engines/halogen/start")
        check(told() is None, "what was chosen anew leaves nothing to tell")
        e = wait("the failure", lambda: (x := self.engine())["state"] == "failed" and x, 60)
        check("Its last words" in e["message"], f"a failed engine should say why: {e['message']}")
        print("     it says: " + e["message"][:200])
        check(e["go_back"] and e["go_back"]["engine"] == e["name"], f"it should offer what ran last: {e['go_back']}")
        check(told() is None, "nothing else was tried")
        step("Go back to what ran last")
        t = int(time.time())
        a.api("POST", "/engines/halogen/go-back")
        self.running(after=t)
        check(self.engine()["go_back"] is None, "nothing to go back from")
        check(a.api("GET", "/engines/halogen")["config"] == d["config"], "with the settings it ran with")
        step("The self-test says why it failed, and that the engine works with the usual settings")
        a.api("POST", "/engines/halogen/stop")
        a.api("PUT", "/engines/halogen/config", new)
        a.api("POST", "/engines/halogen/start")
        wait("the failure", lambda: self.engine()["state"] == "failed", 60)
        found = self.self_test(sleep=False, sound=False, engines=True)
        halogen = next(c for t, c in found.items() if t.startswith("Engine: Halogen "))
        check(found["Chat"]["result"] == "problem" and any("AGENT_GUARD" in l for l in found["Chat"]["log"]), f"why: {found['Chat']}")
        check(halogen["result"] == "works" and found["Back as before"]["result"] == "works", f"with the usual settings: {found}")
        check(a.api("GET", "/engines/halogen")["config"]["extra"] == nonsense, "the user's settings are theirs again")
        # It is started again as it was, and fails again: nothing else is put in its place.
        e = wait("the failure", lambda: (x := self.engine())["state"] == "failed" and x, 60)
        check(e["go_back"], "what worked before the test is still what to go back to")
        t = int(time.time())
        a.api("PUT", "/engines/halogen/config", d["config"])
        if self.engine()["state"] in ("failed", "stopped"):
            a.api("POST", "/engines/halogen/start")
        self.running(after=t)
        step("An app that asks for a model doesn't get the settings that didn't start")
        before = a.api("GET", "/switching")
        a.api("PUT", "/switching", {"on": True, "admins_only": False, "keep": 1, "off": {}})
        bearer = {"Authorization": "Bearer " + a.api("POST", "/keys", {"name": "asks-by-name", "kind": "user"})["secret"]}
        ask = {"model": never, "max_tokens": 5, "messages": [{"role": "user", "content": "Good morning"}]}
        answer = Client(self.base).raw("POST", "/v1/chat/completions", ask, bearer, timeout=120)
        got = a.api("GET", "/engines/halogen")
        check(answer.status == 200 and got["config"]["model"] == never and "HALOGEN_AGENT_GUARD" not in got["config"]["extra"], f"{answer.status} {got['config']}")
        kept = [x for x in got["remembered"]["saves"] if x["name"] == "Your changes from before"]
        check(len(kept) == 1 and kept[0]["config"]["extra"] == nonsense, f"what somebody chose for it is kept: {got['remembered']['saves']}")
        a.api("DELETE", f"/engines/halogen/saves/{kept[0]['id']}")
        a.api("PUT", "/switching", {k: before[k] for k in ("admins_only", "keep")} | {"on": False, "off": {}})
        check(use(mine) == d["config"], "and back")
        a.api("POST", "/failed-start/dismiss")


def from_the_network(saved):
    """A start from the network, with drives to install on. It needs its own halosd."""
    run = Run(HALOS_FAKE_LIVE="1")
    try:
        run.start()
        t = Test(run.base, run.hf, None)
        a = t.admin
        step("Try halOS from a network start: no password until someone chooses one")
        s = a.api("GET", "/session")
        check(s["state"] == "ready" and s["open"] and s["user"]["name"] == "halos_admin", f"the page should open by itself: {s}")
        Client(run.base).api("GET", "/users", expect=401)
        visitor = Client(run.base)
        visitor.api("GET", "/session")
        visitor.api("GET", "/users")
        for path in ("/session", "/setup"):
            c = http.client.HTTPConnection(run.base.split("//")[1], timeout=20)
            c.request("POST" if path == "/setup" else "GET", "/api" + path, json.dumps({"password": PASSWORD}), {"Host": "evil.example", "content-type": "application/json"})
            r = c.getresponse()
            check(r.status == 403 and not r.getheader("set-cookie"), f"a website's own name got {r.status} from {path}")
        a.api("POST", "/setup", {"password": "short"}, expect=400)
        step("Keep the settings on a drive, then install, from a network start")
        check(a.api("GET", "/live")["in_memory"], "it should say that a restart loses everything")
        r = a.api("POST", "/backup/restore", {"password": "backup password", "file": saved})
        check(len(r["missing"]) >= 2, f"a new machine has none of the models: {r}")
        check(a.api("GET", "/overview")["engines"][0]["state"] == "stopped", "the engine can't start without its model")
        m = next(m for m in r["missing"] if m["refusals_removed"])
        a.api("POST", "/models/download", {"catalog": m["id"]}, expect=428)
        a.api("POST", "/models/accept", {"repo": m["repo"]})
        a.api("POST", "/models/download", {"catalog": m["id"]})
        check(a.api("GET", "/recovery-key")["made"] is None, "nothing is encrypted, so there is no recovery key")
        check([d["has"] for d in a.api("GET", "/live/disks")["disks"]] == ["data", "halos"], "drives")
        drive = {"disk": "nvme0n1", "keep": False, "erase": True, "code": "123456"}
        a.api("POST", "/live/begin", {**drive, "what": "install", "code": "000000"}, expect=403)
        a.api("PUT", "/ssh", {"on": True}, expect=400)
        for body in ({**drive, "what": "keep", "erase": False}, {**drive, "what": "install", "keep": True}):
            a.api("POST", "/live/begin", body, expect=400)
        done = lambda what: lambda: (j := a.api("GET", "/live")["job"])["state"] == "done" and j["what"] == what
        a.api("POST", "/live/begin", {**drive, "what": "keep"})
        wait("the move", lambda: a.api("GET", "/session")["state"] == "setup", 20)
        step("Settings on a drive need a password, and one person chooses it")
        for c in (a, visitor):
            c.api("GET", "/users", expect=401)
        s = visitor.api("GET", "/session")
        check(s["state"] == "setup" and not s["open"], f"it should ask for a first password: {s}")
        codes = []
        def choose(p):
            try:
                a2 = Client(run.base)
                a2.api("POST", "/setup", {"password": p})
                codes.append((p, a2))
            except Exception:
                pass
        both = [threading.Thread(target=choose, args=(f"password number {i}",)) for i in range(5)]
        [x.start() for x in both]; [x.join() for x in both]
        check(len(codes) == 1, f"only one may choose the first password, {len(codes)} did")
        s = a.api("GET", "/session")
        check(s["state"] == "signed_out" and not s["open"], f"it should ask for the password now: {s}")
        a.api("POST", "/login", {"name": "halos_admin", "password": codes[0][0]})
        wait("the end of the move", done("keep"), 20)
        check(a.api("GET", "/live")["disk"] == "nvme0n1", "the settings should be on the drive")
        a.api("POST", "/live/begin", {**drive, "what": "install"})
        wait("the install", done("install"), 20)
        step("An install that keeps what is on a drive needs the code from the display too")
        kept = {"disk": "nvme1n1", "what": "install", "keep": True, "erase": False}
        a.api("POST", "/live/begin", kept, expect=403)
        a.api("POST", "/live/begin", {**kept, "code": "000000"}, expect=403)
        a.api("POST", "/live/begin", {**kept, "code": "123456"})
        wait("the install", done("install"), 20)
    finally:
        run.stop()


def over_a_restart():
    """An engine that sleeps still sleeps after halosd starts again, and a request wakes it."""
    with tempfile.TemporaryDirectory() as d:
        run = Run(HALOS_DEV_DIR=d)
        try:
            run.start()
            t = Test(run.base, run.hf, None)
            for part in (t.setup, t.download, t.use):
                part()
            step("halOS starts again while the engine sleeps")
            state = lambda: t.engine()["state"]
            t.admin.api("PUT", "/sleep", {"minutes": 4})
            wait("the engine to fall asleep", lambda: state() == "asleep", 30)
            run.stop()  # at once, so also in the middle of stopping the engine
            run = Run(HALOS_DEV_DIR=d)
            run.start()
            t.base = t.admin.base = run.base
            e = t.engine()
            check(e["state"] == "asleep" and e["model_name"], f"it should still sleep: {e}")
            r = t.admin.raw("POST", "/v1/chat/completions", {"model": e["model_name"], "messages": [{"role": "user", "content": "Good morning"}]})
            check(r.status == 200 and state() == "running", f"it should wake: {r.status} {state()}")
        finally:
            run.stop()


def when_a_sleeping_engine_fails_to_start():
    """A model that no longer starts when a request wakes the engine gives way to the one before. A start
    that fails before the engine runs changes nothing."""
    with tempfile.TemporaryDirectory() as d:
        run = Run(HALOS_DEV_DIR=d)
        try:
            run.start()
            t = Test(run.base, run.hf, None)
            for part in (t.setup, t.download, t.use):
                part()
            a, first = t.admin, t.model["id"]
            fits = [m for m in a.api("GET", "/models")["recommended"] if m["engine"] == "halogen" and m["format"] == "native" and m["estimate"]["verdict"] != "too_big" and m["id"] != first]
            second = min(fits, key=lambda m: m["download"])["id"]
            t.finish(a.api("POST", "/models/download", {"catalog": second})["job"])

            def use(model):
                since = int(time.time())
                a.api("POST", "/engines/halogen/use", {"model": model})
                t.running(after=since)

            def ran_since(model):
                """As after a backup or an older halOS: `model` counts as what ran last."""
                path = os.path.join(d, "state", "model-settings.json")
                with open(path) as f:
                    kept = json.load(f)
                kept["models"][f"halogen/{model}"]["worked"]["at"] = int(time.time()) + 1000
                with open(path, "w") as f:
                    json.dump(kept, f)

            use(second)
            step("A model that no longer starts when a request wakes it gives way to the one before")
            a.api("PUT", "/switching", {"on": True, "admins_only": False, "keep": 1, "off": {}})
            a.api("PUT", "/sleep", {"minutes": 4})
            wait("the engine to fall asleep", lambda: t.engine()["state"] == "asleep", 30)
            name = t.engine()["model_name"]
            ran_since(first)
            # Its files no longer load, as an update that doesn't work would leave them.
            spoilt = {}
            for folder, _, files in os.walk(os.path.join(d, "models", second)):
                for file in (os.path.join(folder, x) for x in files if x.endswith(".hgn")):
                    with open(file, "r+b") as f:
                        f.seek(104)
                        spoilt[file] = f.read(6)
                        f.seek(104)
                        f.write(b"BROKEN")
            check(spoilt, "the model has files")
            hello = [{"role": "user", "content": "Good morning"}]
            r = a.raw("POST", "/v1/chat/completions", {"model": name, "messages": hello}, timeout=120)
            said = r.read().decode()
            # It named the model that didn't start. The one before doesn't answer in its name.
            check(r.status == 404 and "not loaded" in said, f"{r.status} {said}")
            told = wait("the way back", lambda: t.engine()["state"] == "running" and a.api("GET", "/overview")["failed_start"], 60)
            e = t.engine()
            check(e["model"]["id"] == first, f"{e}")
            check(told["model"] == second and told["outcome"] == "model_before", f"{told}")
            # A request for the one that just failed doesn't unload the working one to fail again.
            r = a.raw("POST", "/v1/chat/completions", {"model": second, "messages": hello}, timeout=120)
            said = r.read().decode()
            check(r.status == 503 and "a moment ago" in said and t.engine()["model"]["id"] == first, f"{r.status} {said}")
            r = a.raw("POST", "/v1/chat/completions", {"messages": hello}, timeout=120)
            check(r.status == 200, f"{r.status} {r.read().decode()}")
            a.api("PUT", "/switching", {"on": False, "admins_only": False, "keep": 1, "off": {}})

            step("A start that fails before the engine runs changes nothing")
            for file, was in spoilt.items():
                with open(file, "r+b") as f:
                    f.seek(104)
                    f.write(was)
            use(second)
            a.api("POST", "/failed-start/dismiss")
            ran_since(first)
            os.rename(os.path.join(d, "models", second), os.path.join(d, "models", second + ".away"))
            a.api("POST", "/engines/halogen/restart")
            wait("the failure", lambda: t.engine()["state"] == "failed", 60)
            time.sleep(2)
            e = t.engine()
            check(e["state"] == "failed" and e["model"]["id"] == second and a.api("GET", "/overview")["failed_start"] is None, f"nothing else should be started: {e}")

            step("Settings that don't start are noted, also where nothing else is tried")
            third = sorted(fits, key=lambda m: m["download"])[1]["id"]
            t.finish(a.api("POST", "/models/download", {"catalog": third})["job"])
            a.api("POST", "/engines/halogen/stop")
            nonsense = {"HALOGEN_AGENT_GUARD": "nonsense"}
            a.api("PUT", "/engines/halogen/config", {**a.api("GET", "/engines/halogen")["config"], "model": third, "values": {}, "extra": nonsense})
            a.api("POST", "/engines/halogen/start")
            wait("the failure", lambda: t.engine()["state"] == "failed", 60)

            def noted():
                with open(os.path.join(d, "state", "model-settings.json")) as f:
                    return (json.load(f)["models"].get(f"halogen/{third}") or {}).get("failed")

            wait("the note", lambda: noted() and noted()["extra"] == nonsense, 10)
        finally:
            run.stop()


def where_the_engine_makes_no_audio():
    """A sound model that is already here, on an engine that can't run it, as Halogen 0.24.2 can't."""
    with tempfile.TemporaryDirectory() as d:
        run = Run(HALOS_DEV_DIR=d)
        try:
            run.start()
            t = Test(run.base, run.hf, None)
            t.setup()
            step("An engine that can't make audio: says so, and offers no such model")
            a = t.admin
            sounds = lambda: {m["makes"]: m for m in a.api("GET", "/models")["recommended"] if m["makes"] in ("Music", "Sound effects")}
            wait("the sound packages", lambda: len(sounds()) == 2, 20)
            effect = sounds()["Sound effects"]
            t.finish(a.api("POST", "/models/download", {"catalog": effect["id"]})["job"])
            a.api("POST", "/engines/halogen/use", {"model": effect["id"]})
            t.running()
            run.stop()
            run = Run(HALOS_DEV_DIR=d, HALOS_FAKE_AUDIO="0")
            run.start()
            t.base = a.base = run.base
            check(not t.engine()["audio"], f"engine: {t.engine()}")
            wait("only the downloaded one", lambda: list(sounds()) == ["Sound effects"], 20)
            why = a.api("POST", "/engines/halogen/use", {"model": effect["id"]}, expect=409)["error"]
            check("can't make music or sound effects" in why, why)
            r = a.raw("POST", "/v1/audio/speech", {"input": "rain"})
            said = r.read().decode()
            check(r.status == 501 and "make music or sound effects" in said, f"speech: {r.status} {said}")
        finally:
            run.stop()


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--base")
    p.add_argument("--hf", help="the Hugging Face stand-in's address, to change its speed and read its counters")
    p.add_argument("--model")
    p.add_argument("--more", action="store_true")
    o = p.parse_args()
    run, code = None, 1
    try:
        if not o.base:
            run = Run()
            run.start()
        t = Test((o.base or run.base).rstrip("/"), o.hf or (run and run.hf), o.model)
        for part in (t.setup, *([t.second_drive] if run else []), t.download, *([t.on_the_second_drive] if run else []), t.use, t.chat, t.change, t.cache, t.keys, t.users, t.memories, t.sleep, t.switching, t.second, t.selftest, t.uninstall, t.stop, t.fair, t.accounts, *([t.more] if o.more else [])):
            part()
        if o.more and not o.base:
            from_the_network(t.saved)
            run.stop()  # it has the engine's port
            over_a_restart()
            when_a_sleeping_engine_fails_to_start()
            where_the_engine_makes_no_audio()
        print("Every step passed.")
        code = 0
    except Failed as e:
        print(f"FAILED: {e}", file=sys.stderr)
    except (KeyError, TypeError, IndexError, StopIteration, OSError, ValueError) as e:
        import traceback
        traceback.print_exc()
        print(f"FAILED: an answer without what the contract promises, or no answer: {e!r}", file=sys.stderr)
    finally:
        if run:
            if code and run.lines:
                print("---- the last output of run.sh ----\n" + "".join(run.lines[-30:]), file=sys.stderr)
            run.stop()
    sys.exit(code)


if __name__ == "__main__":
    main()

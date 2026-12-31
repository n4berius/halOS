#!/usr/bin/env python3
"""Sends alerts by email and to the phone through stand-in servers, changes the machine's address, and
goes back to an earlier version."""
import base64
import email
import email.policy
import http.server
import json
import os
import socketserver
import ssl
import subprocess
import sys
import tempfile
import threading
import time

from api_test import HERE, PASSWORD, Client, Failed, Run, check, step, wait

with open(os.path.join(HERE, "..", "Cargo.toml")) as f:
    # Security patches have a fourth number.
    PATCH = next(l for l in f if l.startswith("version")).split('"')[1] + ".1"
USER, SECRET = "me@example.org", "app password"


class Smtp(socketserver.StreamRequestHandler):
    """Enough of a mail server: TLS from the start, STARTTLS, or none."""

    def say(self, text):
        self.wfile.write(text.encode() + b"\r\n")
        self.wfile.flush()

    def secure(self):
        self.request = self.server.tls.wrap_socket(self.request, server_side=True)
        self.rfile, self.wfile, self.encrypted = self.request.makefile("rb"), self.request.makefile("wb"), True

    def handle(self):
        self.encrypted = signed_in = False
        try:
            if self.server.kind == "tls":
                self.secure()
            self.say("220 stand-in")
            while line := self.rfile.readline().decode().strip():
                word = line.split()[0].upper()
                if word == "EHLO":
                    offers = ["stand-in"]
                    if self.server.kind == "starttls" and not self.encrypted:
                        offers.append("STARTTLS")
                    if self.encrypted:
                        offers.append("AUTH PLAIN LOGIN")
                    for i, o in enumerate(offers):
                        self.say(f"250{' ' if i == len(offers) - 1 else '-'}{o}")
                elif word == "STARTTLS":
                    self.say("220 go on")
                    self.secure()
                elif word == "AUTH":
                    signed_in = self.encrypted and base64.b64decode(line.split()[2]).decode() == f"\0{USER}\0{SECRET}"
                    self.say("235 welcome" if signed_in else "535 5.7.8 Bad credentials")
                elif word == "MAIL" and self.server.kind != "none" and not signed_in:
                    self.say("530 5.7.0 Sign in first")
                elif word == "DATA":
                    self.say("354 go on")
                    text = b""
                    while (part := self.rfile.readline()) != b".\r\n":
                        text += part
                    self.server.mails.append(email.message_from_bytes(text, policy=email.policy.default))
                    self.say("250 taken")
                elif word == "QUIT":
                    return self.say("221 bye")
                else:
                    self.say("250 fine")
        except OSError:
            pass  # the other side didn't like the certificate


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = daemon_threads = True

    def __init__(self, kind, tls):
        super().__init__(("127.0.0.1", 0), Smtp)
        self.kind, self.tls, self.mails, self.port = kind, tls, [], self.server_address[1]
        threading.Thread(target=self.serve_forever, daemon=True).start()


def certificate(directory, name):
    files = [os.path.join(directory, f"{name}.{x}") for x in ("pem", "key")]
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes", "-days", "2", "-subj", "/CN=localhost", "-addext", "subjectAltName=DNS:localhost", "-addext", "basicConstraints=critical,CA:FALSE", "-out", files[0], "-keyout", files[1]], check=True, capture_output=True)
    c = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    c.load_cert_chain(*files)
    return files[0], c


class Ntfy(http.server.BaseHTTPRequestHandler):
    """Enough of an ntfy server. `code` is what it answers with."""
    got, code = [], 200

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.send_response(Ntfy.code)
        self.end_headers()
        if Ntfy.code == 200:
            Ntfy.got.append(body)
            self.wfile.write(b'{"id": "stand-in"}')

    def log_message(self, *args):
        pass


def phone(a):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Ntfy)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{server.server_port}"
    step("Alerts to the phone, with a test")
    # So that asking for a certificate below raises a new alert.
    a.api("DELETE", "/https")
    wait("no alert about HTTPS", lambda: not any(x["id"].startswith("https-") for x in a.api("GET", "/overview")["alerts"]), 20)
    check(a.api("GET", "/phone") == {"setup": None, "error": ""}, "it starts off")
    a.api("POST", "/phone/test", expect=400)
    a.api("PUT", "/phone", {"server": "ftp://x"}, expect=400)
    s = a.api("PUT", "/phone", {"server": address + "/"})["setup"]
    check(s["server"] == address and s["topic"].startswith("halos-") and len(s["topic"]) == 26, f"the setup: {s}")
    check(s["link"] == f"ntfy://127.0.0.1:{server.server_port}/{s['topic']}?display=halOS&secure=false" and "<svg" in s["picture"], s["link"])
    time.sleep(3)
    check(not Ntfy.got, f"alerts that were there before aren't sent: {Ntfy.got}")
    a.api("POST", "/phone/test")
    check(len(Ntfy.got) == 1 and Ntfy.got[0]["topic"] == s["topic"], f"the test: {Ntfy.got}")
    again = a.api("PUT", "/phone", {"server": address})["setup"]
    check(again["topic"] == s["topic"], "the topic stays while it is on")

    step("A new alert reaches the phone once, as a headline")
    Ntfy.code = 429
    a.api("PUT", "/https", {"name": "phone.example.org", "provider": None, "credentials": {}})
    wait("the error", lambda: "too many messages" in a.api("GET", "/phone")["error"], 40)
    wait("the alert about the phone", lambda: any(x["id"].startswith("phone-") for x in a.api("GET", "/overview")["alerts"]), 10)
    Ntfy.code = 200
    wait("the alert", lambda: len(Ntfy.got) > 1, 20)
    time.sleep(4)
    check(len(Ntfy.got) == 2, f"it should come once: {Ntfy.got}")
    m = Ntfy.got[1]
    check(m["message"] == "HTTPS needs your attention" and m["title"].startswith("halOS on "), f"only the headline: {m}")
    check(not a.api("GET", "/phone")["error"], "the error should be gone")
    a.api("DELETE", "/phone")
    check(a.api("GET", "/phone")["setup"] is None, "it should be off")
    check(a.api("PUT", "/phone", {"server": address})["setup"]["topic"] != s["topic"], "a new topic after off")
    a.api("DELETE", "/phone")
    server.shutdown()


def webhook(a):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Ntfy)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    address = f"http://127.0.0.1:{server.server_port}/hook/secret-part"
    step("Alerts to a webhook, with a test")
    Ntfy.got.clear()
    a.api("DELETE", "/https")
    wait("no alert about HTTPS", lambda: not any(x["id"].startswith("https-") for x in a.api("GET", "/overview")["alerts"]), 20)
    check(a.api("GET", "/webhook") == {"setup": None, "error": ""}, "it starts off")
    a.api("POST", "/webhook/test", expect=400)
    a.api("PUT", "/webhook", {"url": ""}, expect=400)
    a.api("PUT", "/webhook", {"url": "example.org"}, expect=400)
    s = a.api("PUT", "/webhook", {"url": address})["setup"]
    check(s["server"] == "127.0.0.1" and "secret-part" not in json.dumps(s), f"the address must not come back: {s}")
    a.api("POST", "/webhook/test")
    check(len(Ntfy.got) == 1 and Ntfy.got[0]["text"] == Ntfy.got[0]["content"], f"the test: {Ntfy.got}")
    a.api("PUT", "/webhook", {"url": "", "kinds": s["kinds"]})

    step("A new alert reaches the webhook once")
    Ntfy.code = 500
    a.api("PUT", "/https", {"name": "hook.example.org", "provider": None, "credentials": {}})
    error = wait("the error", lambda: a.api("GET", "/webhook")["error"], 40) and a.api("GET", "/webhook")["error"]
    check("error 500" in error and "secret-part" not in error, error)
    Ntfy.code = 200
    wait("the alert", lambda: len(Ntfy.got) > 1, 20)
    time.sleep(4)
    check(len(Ntfy.got) == 2 and Ntfy.got[1]["alerts"] == [{"title": "HTTPS needs your attention", "level": "warning"}], f"once, as a headline: {Ntfy.got}")
    a.api("DELETE", "/webhook")
    check(a.api("GET", "/webhook")["setup"] is None, "it should be off")
    server.shutdown()


def mail(a, trusted, stranger):
    tls, starttls, none, unknown = Server("tls", trusted), Server("starttls", trusted), Server("none", None), Server("tls", stranger)
    good = {"host": "localhost", "port": tls.port, "security": "tls", "user": USER, "password": SECRET, "from": USER, "to": "you@example.org"}
    step("Set up email, which sends a test")
    check(a.api("GET", "/mail") == {"account": None, "error": ""}, "nothing is set up yet")
    a.api("POST", "/mail/test", expect=400)
    for wrong, says in (({"password": "wrong"}, "refused the user name or password"), ({"to": "nobody"}, "isn't an email address"), ({"port": unknown.port}, "didn't take the email"),
                        ({"security": "none"}, "only sent with encryption"), ({"port": none.port, "security": "starttls"}, "didn't take the email"), ({"port": 1}, "didn't take the email")):
        e = a.api("PUT", "/mail", {**good, **wrong}, expect=400)["error"]
        check(says in e, f"{wrong}: {e}")
        print("     it says: " + e)
    check(a.api("GET", "/mail")["account"] is None and not tls.mails + none.mails + unknown.mails, "a wrong account must not be saved")
    a.api("PUT", "/mail", good)
    check(len(tls.mails) == 1 and tls.mails[0]["to"] == "you@example.org" and "test email" in tls.mails[0]["subject"], f"one test email: {tls.mails}")
    check("password" not in a.api("GET", "/mail")["account"], "the password must not come back")
    a.api("PUT", "/mail", {**good, "password": "", "port": starttls.port, "security": "starttls"})
    check(len(starttls.mails) == 1, "STARTTLS, with the saved password")
    a.api("PUT", "/mail", {**good, "host": "127.0.0.1", "password": ""}, expect=400)
    a.api("PUT", "/mail", {**good, "port": none.port, "security": "none", "user": "", "password": ""})
    check(len(none.mails) == 1, "a server on the own network without a password")
    a.api("PUT", "/mail", good)

    step("A new alert is sent once, and after the server failed")
    time.sleep(3)
    check(len(tls.mails) == 2, f"alerts that were there before aren't sent: {tls.mails[2:]}")
    tls.shutdown()
    tls.server_close()
    before = {x["id"] for x in a.api("GET", "/overview")["alerts"]}
    a.api("PUT", "/https", {"name": "halos.example.org", "provider": None, "credentials": {}})
    wait("the alert about email", lambda: a.api("GET", "/mail")["error"], 30)
    alerts = {x["id"]: x["title"] for x in a.api("GET", "/overview")["alerts"] if x["id"] not in before}
    check(any(i.startswith("mail-") for i in alerts), f"the page should say that no email goes out: {alerts}")
    again = Server.__new__(Server)
    socketserver.ThreadingTCPServer.__init__(again, ("127.0.0.1", tls.port), Smtp)
    again.kind, again.tls, again.mails = "tls", trusted, []
    threading.Thread(target=again.serve_forever, daemon=True).start()
    wait("the email", lambda: again.mails, 20)
    time.sleep(4)
    check(len(again.mails) == 1, f"it should come once: {[m['subject'] for m in again.mails]}")
    m = again.mails[0]
    text = m.get_content()
    check("HTTPS needs your attention" in m["subject"] and "can't be sent" not in text, f"{m['subject']}: {text}")
    print("     " + m["subject"] + "\n     " + text.strip().replace("\n", "\n     "))
    check(not a.api("GET", "/mail")["error"], "the error should be gone")
    a.api("DELETE", "/mail")
    check(a.api("GET", "/mail")["account"] is None, "it should be off")


def address(a, base):
    step("A new address is kept once someone opens it, and goes back otherwise")
    look = lambda: a.api("GET", "/network")
    port = lambda: look()["ports"][0]
    done = lambda: not look()["changing"]
    settled = lambda: wait("the end of the change", done, 20)
    n = look()
    ports = [(p["name"], p["cable"], p["speed"]) for p in n["ports"]]
    check(ports == [("enp1s0", True, 10000), ("enp2s0", False, None), ("enp3s0", True, 10000)], f"ports: {n}")
    check(n["via"] is None or n["via"] == "enp1s0", f"the page comes in on the first port: {n}")
    old = port()
    check(old["automatic"] and old["address"] == "127.0.0.1/8", f"at first the router gives it: {old}")
    fixed = {"device": "enp1s0", "automatic": False, "address": "127.0.0.2/8", "gateway": "127.0.0.3", "dns": ""}
    a.api("PUT", "/network", {**fixed, "address": "127.0.0.2"}, expect=400)
    a.api("PUT", "/network", {**fixed, "device": "wlp4s0"}, expect=404)
    code = a.api("PUT", "/network", fixed)["code"]
    a.api("PUT", "/network", fixed, expect=409)
    someone = Client(base)  # not signed in
    someone.api("POST", "/network/keep/" + "0" * 32, expect=404)
    someone.api("POST", "/network/undo", expect=401)
    wait("the new address", lambda: port()["address"] == "127.0.0.2/8", 10)
    settled()
    check(port() == old, f"nobody came, so the old one should be back: {port()}")
    check("in time" in look()["error"], "it should say why")
    code = a.api("PUT", "/network", fixed)["code"]
    wait("the change in use", lambda: (look()["pending"] or {}).get("ready"), 10)
    someone.api("POST", "/network/keep/" + code)
    settled()
    time.sleep(1)
    n = look()
    check(n["ports"][0]["address"] == "127.0.0.2/8" and not n["ports"][0]["automatic"] and not n["error"], f"it should stay: {n}")
    someone.api("POST", "/network/keep/" + code, expect=404)
    a.api("PUT", "/network", {**fixed, "address": "127.0.0.4/8"})
    wait("the change in use", lambda: (look()["pending"] or {}).get("ready"), 10)
    a.api("POST", "/network/undo")
    settled()
    check(port()["address"] == "127.0.0.2/8" and not look()["error"], f"going back at once: {look()}")
    a.api("PUT", "/network", {"device": "enp2s0", "automatic": True})
    wait("the port without a cable", lambda: done() and look()["error"], 10)
    a.api("PUT", "/network", {"device": "enp1s0", "automatic": True})
    wait("the change in use", lambda: (look()["pending"] or {}).get("ready"), 10)
    someone.api("POST", "/network/keep/" + look()["pending"]["code"])
    settled()
    check(port() == old, f"the router gives it again: {port()}")


def name(a):
    step("The machine's name is changed, and a name that can't work is refused")
    for bad in ["", "my box", "a.local", "-a"]:
        a.api("PUT", "/network/name", {"name": bad}, expect=400)
    check(a.api("PUT", "/network/name", {"name": " Attic "}) == {"name": "attic"}, "in small letters")
    check(a.api("GET", "/network")["hostname"] == "attic", "the network page shows it")
    check(a.api("GET", "/system")["hostname"] == "attic", "and the system page")


def bonds(a):
    step("Ports are combined and taken apart, and both go back if nobody keeps them")
    look = lambda: a.api("GET", "/network")
    settled = lambda: wait("the end of the change", lambda: not look()["changing"], 20)
    before = look()
    two = {"ports": ["enp1s0", "enp3s0"], "mode": "speed", "automatic": True}

    def keep(code):
        wait("the change in use", lambda: (look()["pending"] or {}).get("ready"), 10)
        a.api("POST", "/network/keep/" + code)
        settled()

    a.api("POST", "/network/bond", {**two, "ports": ["enp1s0", "enp1s0"]}, expect=400)
    a.api("POST", "/network/bond", {**two, "ports": ["enp1s0", "eth9"]}, expect=404)
    a.api("POST", "/network/bond", two)
    wait("the bond", lambda: look()["bonds"], 10)
    settled()
    n = look()
    check(n["ports"] == before["ports"] and not n["bonds"] and n["error"], f"nobody kept it: {n}")

    keep(a.api("POST", "/network/bond", two)["code"])
    n = look()
    [bond] = n["bonds"]
    check((bond["name"], bond["mode"], bond["ports"], bond["speed"]) == ("bond0", "speed", ["enp1s0", "enp3s0"], 20000), f"bond: {bond}")
    check(bond["address"] == "127.0.0.1/8" and bond["automatic"], f"the router knows it as the first port: {bond}")
    check([p["bond"] for p in n["ports"]] == ["bond0", None, "bond0"], f"ports: {n}")
    check([p["mac"][-2:] for p in n["ports"]] == ["01", "02", "03"] and bond["mac"].endswith("01"), f"each keeps its own hardware address: {n}")
    a.api("PUT", "/network", {"device": "enp1s0", "automatic": True}, expect=409)
    a.api("POST", "/network/bond", two, expect=409)

    keep(a.api("PUT", "/network", {"device": "bond0", "automatic": False, "address": "127.0.0.5/8", "gateway": "", "dns": ""})["code"])
    [bond] = look()["bonds"]
    check(bond["address"] == "127.0.0.5/8" and bond["mode"] == "speed" and bond["ports"] == two["ports"], f"bond: {bond}")

    a.api("POST", "/network/split", {"bond": "bond9"}, expect=404)
    a.api("POST", "/network/split", {"bond": "bond0"})
    wait("the ports on their own", lambda: not look()["bonds"], 10)
    settled()
    [bond] = look()["bonds"]
    check(bond["address"] == "127.0.0.5/8" and bond["ports"] == two["ports"], f"the bond should be back: {bond}")
    keep(a.api("POST", "/network/split", {"bond": "bond0"})["code"])
    n = look()
    check(not n["bonds"] and [p["bond"] for p in n["ports"]] == [None, None, None], f"apart: {n}")
    check(n["ports"][0]["address"] == "127.0.0.1/8", f"ports: {n}")


class Feed(http.server.BaseHTTPRequestHandler):
    text = "{}"
    keys = None
    approved = False
    older = {}  # version -> engine file, for the versions that can be chosen
    busy = 0  # how many of the next requests get "busy" for an answer

    @classmethod
    def approval(cls, text=None):
        """What a person does with signing/approve.html, by a key of this test."""
        file = os.path.join(cls.keys, "engine.json")
        with open(file, "w") as f:
            f.write(text or cls.text)
        tool = lambda *a: subprocess.run([os.path.join(HERE, "..", "signing", "approval.py"), *a], check=True,
                                         capture_output=True, text=True, env={**os.environ, "KEYS": cls.keys}).stdout.strip()
        tool("engine", file, tool("test-sign", os.path.join(cls.keys, "secret"), tool("request", "engine", file)))
        with open(file + ".sig") as f:
            return f.read()

    def log_message(self, *a):
        pass

    def do_GET(self):
        if Feed.busy:
            Feed.busy -= 1
            self.send_response(503)
            self.end_headers()
            return
        sig = self.path.endswith(".sig")
        text = self.text
        if self.path.endswith(".list"):
            text, sig = "\n".join(self.older), False
        elif "/versions/" in self.path:
            text = self.older.get(self.path.rsplit("/", 1)[1].split(".json")[0])
        found = text is not None and (self.approved or not sig)
        self.send_response(200 if found else 404)
        self.end_headers()
        if found:
            self.wfile.write((self.approval(text) if sig else text).encode())


def ways_in(a, base, dir_):
    step("A package can't write outside its folder, and other pages can't press buttons")
    job = a.api("POST", "/models/download", {"repo": "loom-examples/Escape-loom"})["job"]
    j = wait("the download to stop", lambda: next((x for x in a.api("GET", "/overview")["jobs"] if x["id"] == job and x["state"] in ("failed", "done")), None), 60)
    outside = [os.path.join(d, f) for d, _, fs in os.walk(dir_) for f in fs if "escaped" in d]
    check(j["state"] == "failed" and "trust" in j["message"] and not outside, f"{j}, written: {outside}")
    print("     it says: " + j["message"])
    host = base.split("://")[1]
    for origin, answer in ((base, 200), ("http://" + host.split(":")[0] + ":1", 403), ("https://halos.example.org", 200)):
        r = a.raw("POST", "/api/updates/check", {}, {"Origin": origin})
        check(r.status == answer, f"from {origin}: {r.status}, expected {answer}")
    r = a.raw("GET", "/")
    check("default-src 'self'" in (r.headers.get("Content-Security-Policy") or ""), "pages should say where scripts may come from")


def versions(a, dir_):
    step("Update an engine, go back, and update again")
    with open(os.path.join(HERE, "..", "engines", "halogen.json")) as f:
        new = json.load(f)
    shipped = new["image"]
    old, new["version"], new["image"] = new["version"], "99.1.0", program(shipped, "a")
    Feed.text = json.dumps(new)
    a.api("POST", "/engines/halogen/install", {})
    wait("the engine to install", lambda: on_the_drive(dir_, shipped) == [shipped], 30)
    row = lambda id_: next(u for u in a.api("GET", "/updates")["items"] if u["id"] == id_)
    idle = lambda version: lambda: (u := row("halogen"))["version"] == version and not u["busy"] and u
    check(row("halogen")["previous"] is None, "there is nothing to go back to yet")
    a.api("POST", "/updates/halogen/back")
    wait("the reason", lambda: "no earlier version" in row("halogen")["message"], 5)
    a.api("POST", "/updates/check")
    check(row("halogen")["available"] is None, f"nobody approved it, so it can't be offered: {row('halogen')}")
    Feed.approved = True
    # The feed's host is busy for a moment, which is no reason to find nothing.
    Feed.busy = 2
    a.api("POST", "/updates/check")
    check(row("halogen")["available"] == "99.1.0", f"it should be offered: {row('halogen')}")
    for _ in range(2):
        a.api("POST", "/updates/halogen/install", {})
        u = wait("the new version", idle("99.1.0"), 30)
        check(u["previous"] == old and u["available"] is None, f"the old one should be kept: {u}")
        kept = on_the_drive(dir_, shipped)
        check(kept == sorted([shipped, program(shipped, "a")]), f"both are kept: {kept}")
        a.api("POST", "/updates/halogen/back")
        u = wait("the old version", idle(old), 30)
        check(u["previous"] is None and u["available"] == "99.1.0" and not u["message"], f"the new one should be offered again: {u}")
    step("Choose an older approved version of an engine, and it stays")
    Feed.older = {"0.1.0": json.dumps({**new, "version": "0.1.0", "image": program(shipped, "b")}),
                  old: json.dumps({**new, "version": old, "image": shipped})}
    a.api("POST", "/updates/check")
    check(row("halogen")["versions"] == sorted([old, "0.1.0"], key=lambda v: [int(n) for n in v.split(".")], reverse=True), f"{row('halogen')}")
    a.api("POST", "/updates/halogen/install", {"version": "0.1.0"})
    u = wait("the chosen version", idle("0.1.0"), 30)
    step("Only the version in use and the one before stay on the drive")
    check(u["previous"] is None, f"going back goes to an older one only: {u}")
    two = sorted([shipped, program(shipped, "b")])
    check(on_the_drive(dir_, shipped) == two, f"the one from the update goes: {on_the_drive(dir_, shipped)}")
    a.api("POST", "/updates/check")
    u = row("halogen")
    check(u["version"] == "0.1.0" and u["available"] == "99.1.0", f"a newer one is offered and not taken: {u}")
    a.api("POST", "/updates/halogen/install", {"version": "7.7.7"})
    wait("the reason", lambda: "couldn't get that version" in row("halogen")["message"].lower(), 10)
    a.api("POST", "/updates/halogen/install", {"version": old})
    wait("the version from before", idle(old), 30)
    check(on_the_drive(dir_, shipped) == two, f"the two last used: {on_the_drive(dir_, shipped)}")
    Feed.older = {}
    a.api("POST", "/updates/check")
    check(row("halos")["previous"] == "0.0.0", "halOS has an earlier version")
    a.api("POST", "/updates/halos/back")
    wait("halOS", lambda: not row("halos")["busy"] and not row("halos")["message"], 5)


def program(image, digit):
    """Another version's program, in the same place as `image`."""
    return image.split("@")[0] + "@sha256:" + digit * 64


def on_the_drive(dir_, image):
    """The versions of this program that the stand-in Podman has."""
    listed = os.path.join(dir_, "podman", "images.json")
    if not os.path.exists(listed):
        return []
    with open(listed) as f:
        return sorted(i for i in json.load(f) if i.startswith(image.split("@")[0]))


def waiting_versions(a, dir_):
    step("A version that only waits for its restart isn't the one to go back to")
    with open(os.path.join(HERE, "..", "engines", "halogen.json")) as f:
        file = json.load(f)
    shipped, old = file["image"], file["version"]
    Feed.older = {"0.1.0": json.dumps({**file, "version": "0.1.0", "image": program(shipped, "b")}),
                  old: json.dumps(file)}
    row = lambda: next(u for u in a.api("GET", "/updates")["items"] if u["id"] == "halogen")
    engine = lambda: a.api("GET", "/overview")["engines"][0]
    job = a.api("POST", "/models/download", {"catalog": "qwen3.8-27b"})["job"]
    done = wait("the model", lambda: next((j for j in a.api("GET", "/overview")["jobs"] if j["id"] == job and j["state"] == "done"), None), 90)
    a.api("POST", "/engines/halogen/use", {"model": done["model"]})
    wait("the engine to run", lambda: engine()["state"] == "running" and row()["version"] == "99.1.0", 60)
    at = int(time.time()) + 3600
    for version in ("0.1.0", old):
        a.api("POST", "/updates/halogen/install", {"version": version, "at": at})
        u = wait("the download", lambda: (u := row())["downloaded"] == version and not u["busy"] and u, 30)
        check(u["version"] == "99.1.0", f"the one before still runs: {u}")
    kept = on_the_drive(dir_, shipped)
    check(kept == sorted([shipped, program(shipped, "a")]), f"the one that runs and the one chosen: {kept}")
    a.api("POST", "/updates/halogen/back")
    wait("the one that ran", lambda: (u := row())["version"] == "99.1.0" and not u["downloaded"] and not u["busy"] and engine()["state"] == "running", 60)
    step("After a change of version halOS tests the model again, and can go back from there")
    told = lambda: a.api("GET", "/overview")["update_check"]
    a.api("POST", "/updates/halogen/install", {"version": "0.1.0"})
    c = wait("the check", lambda: (c := told()) and c["state"] in ("same", "worse", "unknown") and c, 120)
    check(c["state"] == "same" and c["back_to"].endswith(" 99.1.0") and "0.1.0" in c["update"], f"{c}")
    a.api("POST", "/update-check", {"back": True})
    wait("the version from before", lambda: (u := row())["version"] == "99.1.0" and not u["busy"] and engine()["state"] == "running", 60)
    check(told() is None, f"answered: {told()}")
    a.api("POST", "/engines/halogen/stop")
    wait("the engine to stop", lambda: engine()["state"] == "stopped", 30)
    step("Nor is one that was chosen while the engine was stopped, and never started")
    for version in ("0.1.0", old):
        a.api("POST", "/updates/halogen/install", {"version": version})
        wait("the version", lambda: (u := row())["version"] == version and not u["busy"] and u, 30)
    kept = on_the_drive(dir_, shipped)
    check(kept == sorted([shipped, program(shipped, "a")]), f"the one that ran stays: {kept}")
    step("An update of a stopped engine goes through, and says there was nothing to compare with")
    told = lambda: a.api("GET", "/overview")["update_check"]
    check(told() is None, f"nothing to say while it is stopped: {told()}")
    a.api("POST", "/engines/halogen/start")
    wait("the engine to run", lambda: engine()["state"] == "running", 60)
    c = wait("the note", lambda: (c := told()) and c["state"] == "unknown" and c, 30)
    check("nothing to compare" in c["why"] and c["rows"] == [], f"{c}")
    a.api("POST", "/update-check", {"back": False})
    a.api("POST", "/engines/halogen/stop")
    wait("the engine to stop", lambda: engine()["state"] == "stopped", 30)


def patches(a):
    step("Let security patches install by themselves")
    row = lambda: next(u for u in a.api("GET", "/updates")["items"] if u["id"] == "halos")
    check(row()["patch"] and row()["available"] == PATCH, f"the patch should be offered: {row()}")
    check(any(PATCH in x["title"] for x in a.api("GET", "/overview")["alerts"]), "the bell should name the patch")
    check(not a.api("GET", "/updates")["auto_patches"] and not row()["restart_at"], "nothing installs by itself at first")
    a.api("PUT", "/updates/patches", {"on": True})
    u = wait("the patch", lambda: (u := row())["restart_at"] and u, 10)
    check(u["downloaded"] == PATCH and time.localtime(u["restart_at"]).tm_hour == 3, f"it should restart into it at night: {u}")
    a.api("PUT", "/updates/patches", {"on": False})
    a.api("POST", "/updates/halos/cancel")
    check(not row()["restart_at"], "the restart is called off")


def iommu(a):
    step("Turn the IOMMU off and on, now, later and not after all")
    get = lambda: {k: v for k, v in a.api("GET", "/iommu").items()}
    npu = lambda: a.api("GET", "/engines/halogen")["config"]["npu_models"]
    check(get() == {"off": False, "off_next": False, "can_change": True, "restart_at": None}, f"at first: {get()}")
    job = a.api("POST", "/models/download", {"catalog": "qwen3-embedding-0.6b"})["job"]
    def here():
        j = next(j for j in a.api("GET", "/overview")["jobs"] if j["id"] == job)
        check(j["state"] != "failed", f"the NPU model: {j}")
        return j["state"] == "done"
    wait("the NPU model", here, 60)
    a.api("PUT", "/engines/halogen/config", {"mode": "both", "npu_models": ["qwen3-embedding-0.6b"]})
    check(npu() == ["qwen3-embedding-0.6b"], "an NPU model should be on")
    a.api("PUT", "/iommu", {"off": True, "at": int(time.time()) - 5}, expect=400)
    check(npu() and not get()["off_next"], "a refused change may do nothing")
    a.api("PUT", "/iommu", {"off": True, "at": int(time.time()) + 3600})
    s = get()
    check(not s["off"] and s["off_next"] and s["restart_at"], f"it should wait: {s}")
    check(npu() == [], "the engine can't use the NPU after the restart")
    a.api("PUT", "/iommu", {"off": False})
    check(get() == {"off": False, "off_next": False, "can_change": True, "restart_at": None}, f"taken back: {get()}")
    a.api("PUT", "/iommu", {"off": True})
    check(not get()["off"], "nothing changes before the restart")
    a.api("POST", "/system/power", {"action": "restart"})
    check(get()["off"] and get()["off_next"], f"after the restart: {get()}")
    a.api("PUT", "/iommu", {"off": False, "at": int(time.time()) + 2})
    wait("the restart at that time", lambda: not get()["off"], 10)


def restored_engines(a, dir_):
    step("A restored backup brings an engine file only with its maker's approval")
    engines = os.path.join(dir_, "state", "engines")
    file, sig = os.path.join(engines, "halogen.json"), os.path.join(engines, "halogen.json.sig")
    row = lambda: next(u for u in a.api("GET", "/updates")["items"] if u["id"] == "halogen")
    idle = lambda version: lambda: (u := row())["version"] == version and not u["busy"] and not u["message"] and u
    old = row()["version"]
    a.api("POST", "/updates/halogen/install", {})
    wait("the new version", idle("99.1.0"), 30)
    with open(file) as f, open(sig) as g:
        new, approval = f.read(), g.read()
    check(json.loads(new)["version"] == "99.1.0" and json.loads(approval)["signature"], "the approval should be kept beside the engine file")
    users = [u["name"] for u in a.api("GET", "/users")]
    with_approval = a.api("POST", "/backup", {"password": "backup password"})
    # As a machine that updated its engine before halOS kept approvals, and one with a file nobody approved.
    os.remove(sig)
    other = {**json.loads(new), "id": "notapproved", "name": "Not approved", "image": "registry.example.org/some/engine@sha256:" + "0" * 64}
    with open(os.path.join(engines, "notapproved.json"), "w") as f:
        json.dump(other, f)
    ids = lambda: [u["id"] for u in a.api("GET", "/updates")["items"]]
    wait("the other engine", lambda: "notapproved" in ids(), 10)
    without = a.api("POST", "/backup", {"password": "backup password"})
    os.remove(os.path.join(engines, "notapproved.json"))
    wait("the other engine to go", lambda: "notapproved" not in ids(), 10)
    a.api("POST", "/updates/check")
    check(os.path.exists(sig) and json.load(open(sig))["text"] == json.loads(approval)["text"], "the approval that was missing should be fetched again")
    a.api("POST", "/updates/halogen/back")
    wait("the old version", idle(old), 30)
    a.api("POST", "/users", {"name": "later", "password": "long enough", "role": "user"})
    r = a.api("POST", "/backup/restore", {"password": "backup password", "file": without})
    check(sorted((e["id"], e["version"]) for e in r["skipped_engines"]) == [("halogen", "99.1.0"), ("notapproved", "99.1.0")], f"both should be left out: {r}")
    check(not os.path.exists(os.path.join(engines, "notapproved.json")) and "notapproved" not in ids(), "an engine file without an approval was written")
    check(json.load(open(file))["version"] == old, "the engine file here should stay")
    check([u["name"] for u in a.api("GET", "/users")] == users, "the users should be as in the backup")
    wait("the engine as it was", idle(old), 30)
    r = a.api("POST", "/backup/restore", {"password": "backup password", "file": with_approval})
    check(r["skipped_engines"] == [], f"an approved engine file should come back: {r}")
    check(open(file).read() == new and open(sig).read() == approval, "the engine file and its approval should be back")
    wait("the newer engine", idle("99.1.0"), 30)


def main():
    code, run = 1, None
    with tempfile.TemporaryDirectory() as d:
        try:
            file, trusted = certificate(d, "trusted")
            _, stranger = certificate(d, "stranger")
            Feed.keys = os.path.join(d, "keys")
            os.mkdir(Feed.keys)
            secret = os.path.join(Feed.keys, "secret")
            subprocess.run(["openssl", "ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", secret], check=True)
            for k in ("main", "spare"):
                subprocess.run(["openssl", "ec", "-in", secret, "-pubout", "-out", os.path.join(Feed.keys, k + ".pem")], check=True, capture_output=True)
            feed = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Feed)
            threading.Thread(target=feed.serve_forever, daemon=True).start()
            run = Run(SSL_CERT_FILE=file, HALOS_DEV_DIR=os.path.join(d, "halos"), HALOS_PRETEND_UPDATE=PATCH, HALOS_ENGINE_FEED=f"http://127.0.0.1:{feed.server_port}", HALOS_KEYS_DIR=Feed.keys)
            run.start()
            a = Client(run.base)
            a.api("POST", "/setup", {"password": PASSWORD})
            versions(a, os.path.join(d, "halos"))
            patches(a)
            ways_in(a, run.base, os.path.join(d, "halos"))
            iommu(a)
            address(a, run.base)
            bonds(a)
            name(a)
            mail(a, trusted, stranger)
            phone(a)
            webhook(a)
            restored_engines(a, os.path.join(d, "halos"))
            waiting_versions(a, os.path.join(d, "halos"))
            print("Every step passed.")
            code = 0
        except Failed as e:
            print(f"FAILED: {e}", file=sys.stderr)
        finally:
            if run:
                if code:
                    print("---- the last output of run.sh ----\n" + "".join(run.lines[-30:]), file=sys.stderr)
                run.stop()
    sys.exit(code)


if __name__ == "__main__":
    main()

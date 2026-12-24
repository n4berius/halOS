#!/usr/bin/env python3
"""Gets real certificates from Pebble, Let's Encrypt's own test server, through a stand-in of every DNS
provider and through port 80, and opens the web UI with them. Needs the programs on PATH or in PEBBLE_DIR:

  GOBIN=DIR go install github.com/letsencrypt/pebble/v2/cmd/pebble@latest github.com/letsencrypt/pebble/v2/cmd/pebble-challtestsrv@latest
"""
import http.client, http.server, json, os, shutil, socket, ssl, subprocess, sys, tempfile, threading, urllib.parse, urllib.request
from xml.sax.saxutils import quoteattr

from api_test import Failed, Run, Client, check, free_port, step, wait

DOMAIN = "example.org"
GOOD = {"token": "good-token", "key": "good-key", "secret": "good-secret", "user": "someone"}
DIRECT = urllib.request.build_opener(urllib.request.ProxyHandler({}))


class Dns(http.server.BaseHTTPRequestHandler):
    """Every provider, each under its own name. Text records go to the DNS server that Pebble asks."""

    records, changes, manage = {}, [], ""
    late = 0  # this many records never show up
    # Namecheap replaces everything at once, so what was there before must come back unharmed.
    hosts = [("@", "A", "192.0.2.7", "10", "1800"), ("@", "TXT", 'v=spf1 include:"a&b" <x> ~all', "10", "300"), ("mail", "MX", "mx.example.net.", "5", "1800")]
    first, email = list(hosts), "MX"

    def log_message(self, *a):
        pass

    def answer(self, status, body, kind="application/json"):
        data = body.encode() if isinstance(body, str) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    @classmethod
    def txt(cls, name, value):
        value = value.strip('"')
        cls.changes.append((name, value))
        if value and cls.late:
            cls.late -= 1
            value = "not yet"
        what = "set-txt" if value else "clear-txt"
        DIRECT.open(urllib.request.Request(f"{cls.manage}/{what}", json.dumps({"host": name + ".", "value": value}).encode()), timeout=5).read()

    def handle_any(self):
        url = urllib.parse.urlsplit(self.path)
        _, provider, *path = url.path.split("/")
        query = dict(urllib.parse.parse_qsl(url.query, keep_blank_values=True))
        text = self.rfile.read(int(self.headers.get("content-length") or 0)).decode()
        getattr(self, provider)(self.command, "/".join(path), query, text)

    do_GET = do_POST = do_DELETE = do_PATCH = handle_any

    def bearer(self, word="Bearer"):
        if self.headers.get("authorization") == f"{word} {GOOD['token']}":
            return True
        self.answer(403, {"errors": [{"message": "Invalid access token"}]})

    def cloudflare(self, method, path, query, text):
        if not self.bearer():
            return
        if path == "zones":
            return self.answer(200, {"result": [{"id": "z1"}] if query["name"] == DOMAIN else []})
        if method == "POST":
            b = json.loads(text)
            self.records["cf"] = b["name"]
            self.txt(b["name"], b["content"])
            return self.answer(200, {"result": {"id": "cf"}})
        self.txt(self.records.pop(path.split("/")[-1]), "")
        self.answer(200, {"result": {}})

    def porkbun(self, method, path, query, text):
        b = json.loads(text)
        if (b["apikey"], b["secretapikey"]) != (GOOD["key"], GOOD["secret"]):
            return self.answer(400, {"status": "ERROR", "message": "Invalid API key. (002)"})
        if path.startswith("dns/retrieve/") and not path.endswith("/" + DOMAIN):
            return self.answer(400, {"status": "ERROR", "message": "Invalid domain."})
        if path == f"dns/create/{DOMAIN}":
            self.records[77] = f"{b['name']}.{DOMAIN}"
            self.txt(self.records[77], b["content"])
        if path == f"dns/delete/{DOMAIN}/77":
            self.txt(self.records.pop(77), "")
        self.answer(200, {"status": "SUCCESS", "id": 77})

    def digitalocean(self, method, path, query, text):
        if not self.bearer():
            return
        if not path.startswith(f"domains/{DOMAIN}"):
            return self.answer(404, {"id": "not_found", "message": "The resource was not found."})
        if method == "POST":
            b = json.loads(text)
            self.records[5] = f"{b['name']}.{DOMAIN}"
            self.txt(self.records[5], b["data"])
        if method == "DELETE":
            self.txt(self.records.pop(5), "")
        self.answer(200, {"domain_record": {"id": 5}})

    def hetzner(self, method, path, query, text):
        if not self.bearer():
            return
        if not path.startswith(f"zones/{DOMAIN}"):
            return self.answer(404, {"error": {"code": "not_found", "message": "zone not found"}})
        if method == "POST":
            name = path.split("/")[3] + "." + DOMAIN
            value = json.loads(text)["records"][0]["value"]
            self.txt(name, value if path.endswith("add_records") else "")
        self.answer(200, {"action": {"id": 1, "status": "running"}})

    def desec(self, method, path, query, text):
        if not self.bearer("Token"):
            return
        if path == "domains/":
            return self.answer(200, [{"name": DOMAIN}] if query["owns_qname"].endswith(DOMAIN) else [])
        if method == "POST":
            b = json.loads(text)
            self.records["desec"] = b["records"]
            self.txt(f"{b['subname']}.{DOMAIN}", b["records"][0])
        if method == "PATCH":
            left = json.loads(text)["records"]
            self.txt(path.split("/")[3] + "." + DOMAIN, left[0] if left else "")
            self.records["desec"] = left
        if method == "GET" and not self.records.get("desec"):
            return self.answer(404, {"detail": "Not found."})
        self.answer(200, {"records": self.records.get("desec")})

    def duckdns(self, method, path, query, text):
        if query["token"] != GOOD["token"]:
            return self.answer(200, "KO", "text/plain")
        # DuckDNS has one text record for a name and everything under it.
        self.txt(f"_acme-challenge.{query['domains']}.duckdns.org", query["txt"])
        self.answer(200, "OK", "text/plain")

    def namecheap(self, method, path, query, text):
        if path == "getip":
            return self.answer(200, "192.0.2.1", "text/plain")
        f = dict(urllib.parse.parse_qsl(text, keep_blank_values=True))
        say = lambda status, inner: self.answer(200, f'<?xml version="1.0"?><ApiResponse Status="{status}">{inner}</ApiResponse>', "text/xml")
        if (f["ApiUser"], f["ApiKey"], f["ClientIp"]) != (GOOD["user"], GOOD["key"], "192.0.2.1"):
            return say("ERROR", '<Errors><Error Number="1011102">API Key is invalid or API access has not been enabled</Error></Errors>')
        if f"{f['SLD']}.{f['TLD']}" != DOMAIN:
            return say("ERROR", '<Errors><Error Number="2019166">Domain not found</Error></Errors>')
        if f["Command"].endswith("getHosts"):
            rows = "".join(f'<host HostId="{i}" Name={quoteattr(n)} Type="{t}" Address={quoteattr(a, {chr(34): "&quot;"})} MXPref="{m}" TTL="{ttl}" />' for i, (n, t, a, m, ttl) in enumerate(self.hosts))
            return say("OK", f'<Errors /><CommandResponse><DomainDNSGetHostsResult Domain="{DOMAIN}" EmailType="{Dns.email}" IsUsingOurDNS="true">{rows}</DomainDNSGetHostsResult></CommandResponse>')
        Dns.email = f.get("EmailType", "NONE")
        Dns.hosts = [tuple(f[k + str(i)] for k in ("HostName", "RecordType", "Address", "MXPref", "TTL")) for i in range(1, sum(k.startswith("HostName") for k in f) + 1)]
        ours = [h for h in self.hosts if h[0].startswith("_acme-challenge")]
        self.txt(f"{ours[0][0] if ours else '_acme-challenge.namecheap'}.{DOMAIN}", ours[0][2] if ours else "")
        say("OK", '<Errors /><CommandResponse><DomainDNSSetHostsResult IsSuccess="true" /></CommandResponse>')


def certificates(dir_):
    """A small authority for Pebble's own address."""
    run = lambda *a: subprocess.run(["openssl", *a], cwd=dir_, check=True, capture_output=True)
    run("req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", "ca.key", "-out", "ca.pem", "-days", "2", "-subj", "/CN=Test CA", "-addext", "keyUsage=critical,keyCertSign")
    run("req", "-newkey", "rsa:2048", "-nodes", "-keyout", "key.pem", "-out", "csr.pem", "-subj", "/CN=localhost")
    with open(os.path.join(dir_, "ext"), "w") as f:
        f.write("subjectAltName=DNS:localhost,IP:127.0.0.1\nbasicConstraints=CA:FALSE\n")
    run("x509", "-req", "-in", "csr.pem", "-CA", "ca.pem", "-CAkey", "ca.key", "-CAcreateserial", "-days", "2", "-extfile", "ext", "-out", "cert.pem")


def program(name):
    found = shutil.which(name, path=os.pathsep.join([os.environ.get("PEBBLE_DIR", ""), os.environ["PATH"]]))
    return found or sys.exit(f"{name} isn't here.\n\n{__doc__}")


def main():
    pebble, dns_server = program("pebble"), program("pebble-challtestsrv")
    for k in [k for k in os.environ if k.lower().endswith("_proxy")]:
        del os.environ[k]
    dir_, others, run = tempfile.mkdtemp(prefix="halos-https-"), [], None
    code = 1
    try:
        certificates(dir_)
        acme, manage, dns, dns_manage, tls = (free_port() for _ in range(5))
        fake = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Dns)
        threading.Thread(target=fake.serve_forever, daemon=True).start()
        Dns.manage = f"http://127.0.0.1:{dns_manage}"
        os.environ.update(
            HALOS_LISTEN_TLS=f"127.0.0.1:{tls}", HALOS_ACME_DIRECTORY=f"https://localhost:{acme}/dir",
            HALOS_ACME_ROOT=os.path.join(dir_, "ca.pem"), HALOS_DNS_API=f"http://127.0.0.1:{fake.server_port}")
        run = Run()
        run.start()
        config = {"pebble": {
            "listenAddress": f"127.0.0.1:{acme}", "managementListenAddress": f"127.0.0.1:{manage}", "certificate": "cert.pem", "privateKey": "key.pem",
            "httpPort": int(run.base.rsplit(":", 1)[1]), "tlsPort": 5001, "ocspResponderURL": "", "externalAccountBindingRequired": False}}
        with open(os.path.join(dir_, "pebble.json"), "w") as f:
            json.dump(config, f)
        log = open(os.path.join(dir_, "log"), "w")
        off = ["-http01", "", "-https01", "", "-tlsalpn01", "", "-doh", ""]
        others.append(subprocess.Popen([dns_server, "-dnsserver", f"127.0.0.1:{dns}", "-management", f"127.0.0.1:{dns_manage}", "-defaultIPv6", "", *off], stdout=log, stderr=log))
        others.append(subprocess.Popen([pebble, "-config", "pebble.json", "-dnsserver", f"127.0.0.1:{dns}"], cwd=dir_, stdout=log, stderr=log, env={**os.environ, "PEBBLE_VA_NOSLEEP": "1", "PEBBLE_WFE_NONCEREJECT": "0"}))
        trust = ssl.create_default_context(cafile=os.path.join(dir_, "ca.pem"))

        def root():
            try:
                with urllib.request.build_opener(urllib.request.ProxyHandler({}), urllib.request.HTTPSHandler(context=trust)).open(f"https://localhost:{manage}/roots/0", timeout=2) as r:
                    return r.read().decode()
            except OSError:
                return None

        web = ssl.create_default_context(cadata=wait("Pebble", root, 20))
        a = Client(run.base)
        a.api("POST", "/setup", {"password": "correct horse"})

        def visit(name):
            """Opens the web UI at this name, as a browser that trusts only Pebble."""
            c = http.client.HTTPSConnection(name, tls, context=web, timeout=5)
            c._create_connection = lambda _, *b, **k: socket.create_connection(("127.0.0.1", tls), 5)
            c.request("GET", "/api/session")
            return json.loads(c.getresponse().read())["state"]

        def ask(**body):
            a.api("PUT", "/https", body)
            return wait("the certificate", lambda: (h := a.api("GET", "/https")) and not h["busy"] and h, 60)

        step("Without a certificate nobody is let in, and wrong names are refused")
        try:
            visit("halos.example.org")
            raise Failed("it answered without a certificate")
        except (ssl.SSLError, ConnectionError):
            pass
        for name in ("halos", "halos.local", "192.168.1.9", "a/b.org"):
            a.api("PUT", "/https", {"name": name}, expect=400)
        providers = a.api("GET", "/https")["providers"]
        a.api("PUT", "/https", {"name": "halos.example.org", "provider": "cloudflare"}, expect=400)
        for p in providers:
            # Each its own name: who proved one lately isn't asked again.
            name = "halos.duckdns.org" if p["id"] == "duckdns" else f"{p['id']}.{DOMAIN}"
            step(f"A certificate through {p['name']}")
            good = {f["id"]: GOOD[f["id"]] for f in p["fields"]}
            secret = next(f["id"] for f in p["fields"] if f["secret"])
            h = ask(name=name, provider=p["id"], credentials={**good, secret: "wrong-one"})
            check(h["error"] and "wrong-one" not in h["error"], f"a wrong key should be reported: {h['error']}")
            print("     a wrong key: " + h["error"])
            Dns.changes.clear()
            h = ask(name=name, provider=p["id"], credentials=good)
            check(not h["error"] and h["url"] == "https://" + name and h["expires"], f"{h}")
            check(not any(v in json.dumps(h) for v in ("good-token", "good-key", "good-secret")), "the page must not get the keys back")
            check(visit(name) == "signed_out", "the web UI should answer")
            check(len(Dns.changes) == 2 and Dns.changes[1] == (f"_acme-challenge.{name}", ""), f"the record should be gone: {Dns.changes}")
            check(ask(name=name, provider=p["id"])["error"] == "", "the kept key should do")
        check((Dns.hosts, Dns.email) == (Dns.first, "MX"), f"Namecheap's other records changed: {Dns.hosts}, {Dns.email}")
        step("A record that shows up late gets a second, longer try")
        Dns.late = 1
        h = ask(name=f"late.{DOMAIN}", provider="cloudflare", credentials=GOOD)
        check(not h["error"] and visit(f"late.{DOMAIN}") == "signed_out" and Dns.late == 0, f"{h}")
        step("A certificate over port 80")
        h = ask(name="web.example.net")
        check(not h["error"] and visit("web.example.net") == "signed_out", f"{h}")
        step("Pages at the name move to HTTPS, the rest stays, and signing in there works")
        port = int(run.base.rsplit(":", 1)[1])

        def plain(path, host, method="GET", **headers):
            c = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
            c.request(method, path, headers={"Host": host, **headers})
            r = c.getresponse()
            r.read()
            return r.status, r.getheader("location")
        check(plain("/", "web.example.net") == (307, "https://web.example.net/"), f"{plain('/', 'web.example.net')}")
        for args in (("/", f"127.0.0.1:{port}"), ("/api/session", "web.example.net"), ("/", "other.example.net")):
            check(plain(*args)[0] == 200, f"{args} should stay on http")
        check(plain("/", "web.example.net", **{"X-Forwarded-Proto": "https"})[0] == 200, "behind a proxy it should stay")
        check(plain("/v1/models", "web.example.net")[0] == 401, "apps should stay on http")
        c = http.client.HTTPSConnection("web.example.net", tls, context=web, timeout=20)
        c._create_connection = lambda *b, **k: socket.create_connection(("127.0.0.1", tls), 5)
        c.request("POST", "/api/login", json.dumps({"name": "halos_admin", "password": "correct horse"}), {"content-type": "application/json", "x-halos": "1"})
        r = c.getresponse()
        r.read()
        cookie = r.getheader("set-cookie") or ""
        check(cookie.startswith("__Host-halos_session=") and "Secure" in cookie and "Path=/;" in cookie, "the cookie should be for HTTPS only")
        c.request("GET", "/api/session", headers={"Cookie": cookie.split(";")[0]})
        check(json.loads(c.getresponse().read())["state"] == "ready", "that cookie should sign in")
        step("A name that points elsewhere says why, and the old certificate stays")
        DIRECT.open(urllib.request.Request(f"{Dns.manage}/add-a", json.dumps({"host": "gone.example.net.", "addresses": ["127.0.0.9"]}).encode())).read()
        h = ask(name="gone.example.net")
        check("couldn't check the name" in h["error"], f"{h}")
        print("     it says: " + h["error"][:200])
        check(visit("web.example.net") == "signed_out", "the old one should still work")
        check(any(x["title"].startswith("HTTPS") for x in a.api("GET", "/overview")["alerts"]), "there should be an alert")
        step("Turn it off")
        a.api("DELETE", "/https")
        check(a.api("GET", "/https")["url"] is None, "it should be off")
        print("Every step passed.")
        code = 0
    except Failed as e:
        print(f"FAILED: {e}", file=sys.stderr)
        with open(os.path.join(dir_, "log")) as f:
            print("".join(f.readlines()[-15:]) + "".join(run.lines[-10:] if run else []), file=sys.stderr)
    finally:
        for o in others:
            o.terminate()
        if run:
            run.stop()
        shutil.rmtree(dir_, ignore_errors=True)
    sys.exit(code)


if __name__ == "__main__":
    main()

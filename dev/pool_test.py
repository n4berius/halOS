#!/usr/bin/env python3
"""A lead and a worker: two halOS on stand-ins, on this computer. Pairs them, runs a model on the
worker from the lead, sends requests through the lead, turns the worker off and on, and lets it go.

  dev/pool_test.py

It stops at the first failure, and exits 0 only when every step passed.
"""
import json
import os
import shutil
import socket
import ssl
import subprocess
import tempfile
import base64
import urllib.request
import http.client

from api_test import HERE, PASSWORD, Client, Failed, Run, check, free_port, step, wait


def engines_on(port, to):
    """The engine files with another port, so that two engines run on one computer."""
    os.makedirs(to)
    with open(os.path.join(HERE, "..", "engines", "halogen.json")) as f:
        text = f.read()
    with open(os.path.join(to, "halogen.json"), "w") as f:
        f.write(text.replace("8731", str(port)))


def pair(lead, address, code, expect=200):
    return lead.api("POST", "/pool/workers", {"address": address, "code": code}, expect=expect)


def chat(c, model, key, text="Say something."):
    body = {"model": model, "messages": [{"role": "user", "content": text}], "max_tokens": 20}
    r = c.raw("POST", "/v1/chat/completions", body, {"Authorization": "Bearer " + key})
    return r.status, json.loads(r.read())


def stranger(port, certificate):
    """Asks the worker's link for its state, with a certificate of one's own or none."""
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    if certificate:
        ctx.load_cert_chain(*certificate)
    c = http.client.HTTPSConnection("127.0.0.1", port, context=ctx, timeout=10)
    try:
        c.request("GET", "/link/status")
        return c.getresponse().status
    except (ssl.SSLError, ConnectionError, http.client.RemoteDisconnected):
        return None


def identity(run_dir, folder):
    """The certificate a halOS uses on its links, taken from what it wrote down."""
    with open(os.path.join(run_dir, "state", "link.json")) as f:
        kept = json.load(f)["identity"]
    files = []
    for name, label in (("cert", "CERTIFICATE"), ("key", "PRIVATE KEY")):
        files.append(os.path.join(folder, f"lead-{name}.pem"))
        text = base64.encodebytes(bytes(kept[name])).decode()
        with open(files[-1], "w") as f:
            f.write(f"-----BEGIN {label}-----\n{text}-----END {label}-----\n")
    return files


def ask(port, files, method, path, body=None):
    """What a worker answers whoever holds these certificates."""
    ctx = ssl.create_default_context()
    ctx.check_hostname = False
    ctx.verify_mode = ssl.CERT_NONE
    ctx.load_cert_chain(*files)
    c = http.client.HTTPSConnection("127.0.0.1", port, context=ctx, timeout=30)
    c.request(method, path, body=body)
    r = c.getresponse()
    return r.status, r.read()


def as_lead(port, files, path):
    """The status a worker answers its lead with, for a path that the lead's page never asks."""
    return ask(port, files, "GET", path)[0]


def library(port, files, hub, models_dir):
    """halOS Nexus gives the machine a model it keeps, and only the model's own files stay."""
    models = json.loads(ask(port, files, "GET", "/api/library")[1])["models"]
    # A small one of those not there yet, so the test is quick.
    new = min((m for m in models if not m["here"] and not any(f["github"] for f in m["files"])), key=lambda m: m["gib"])
    base = f"/api/library/{new['engine']}/{new['id']}"
    status, answer = ask(port, files, "POST", base)
    check(status == 409, f"finished with no files: {status} {answer}")
    for n, f in enumerate(new["files"]):
        with urllib.request.urlopen(f"{hub}/{f['repo']}/resolve/{f['revision']}/{f['path']}", timeout=60) as r:
            data = r.read()
        url, size = f"{base}/{n}", len(data)
        wrong = bytes([data[0] ^ 1]) + data[1:]
        status, answer = ask(port, files, "PUT", f"{url}?at=0&size={size}", wrong)
        check(status >= 400 and b"isn't the model's own" in answer, f"wrong bytes stayed: {status} {answer}")
        half = size // 2
        status, answer = ask(port, files, "PUT", f"{url}?at=0&size={size}", data[:half])
        check(status >= 400, f"half a file counted: {status} {answer}")
        have = json.loads(ask(port, files, "GET", url)[1])
        check(have == {"done": False, "have": half}, f"{have}")
        status, answer = ask(port, files, "PUT", f"{url}?at={half}&size={size}", data[half:])
        check(status == 200, f"the rest: {status} {answer}")
        check(json.loads(ask(port, files, "GET", url)[1])["done"], "not kept")
    status, answer = ask(port, files, "POST", base)
    check(status == 200, f"finish: {status} {answer}")
    models = json.loads(ask(port, files, "GET", "/api/library")[1])["models"]
    check(next(m for m in models if m["id"] == new["id"] and m["engine"] == new["engine"])["here"], "it doesn't count as here")
    # Another version of it is left to the update, which keeps the old one to go back to.
    mark = os.path.join(models_dir, new["id"], ".halos-complete")
    with open(mark) as f:
        revision = f.read()
    with open(mark, "w") as f:
        f.write("an-older-version")
    status, answer = ask(port, files, "PUT", f"{base}/0?at=0&size=1", b"x")
    check(status == 409 and b"Another version" in answer, f"written over an older version: {status} {answer}")
    with open(mark, "w") as f:
        f.write(revision)
    # Half a file of another, for the disconnect to clear away.
    other = min((m for m in models if not m["here"] and m["id"] != new["id"] and not any(f["github"] for f in m["files"])), key=lambda m: m["gib"])
    ask(port, files, "PUT", f"/api/library/{other['engine']}/{other['id']}/0?at=0&size=100", b"x" * 10)
    check(os.path.exists(os.path.join(models_dir, ".nexus", other["id"], "0")), "the part isn't kept apart")
    status, answer = ask(port, files, "GET", f"/api/library/{new['engine']}/no-such-model/0")
    check(status == 404, f"{status} {answer}")


# What halOS Nexus may ask and a lead may not.
NEXUS_ONLY = ("/link/accounts", "/api/logs", "/api/engines", "/api/self-test", "/api/jobs", "/api/library")


def certificate(folder):
    files = os.path.join(folder, "cert.pem"), os.path.join(folder, "key.pem")
    subprocess.run(["openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:prime256v1", "-nodes", "-days", "1", "-subj", "/CN=stranger", "-out", files[0], "-keyout", files[1]], check=True, capture_output=True)
    return files


def main():
    tmp = tempfile.mkdtemp(prefix="halos-pool.")
    runs = []
    try:
        link = free_port()
        engines_on(free_port(), os.path.join(tmp, "engines"))
        worker_env = {"HALOS_DEV_DIR": os.path.join(tmp, "worker"), "HALOS_LISTEN_LINK": f"127.0.0.1:{link}", "HALOS_ENGINES_DIR": os.path.join(tmp, "engines")}
        step("Start two halOS")
        lead_env = {"HALOS_DEV_DIR": os.path.join(tmp, "lead"), "HALOS_LISTEN_LINK": f"127.0.0.1:{free_port()}"}
        lr = Run(**lead_env)
        runs.append(lr)
        wr = Run(**worker_env)
        runs.append(wr)
        lr.start()
        wr.start()
        lead, worker = Client(lr.base), Client(wr.base)
        for c in (lead, worker):
            c.api("POST", "/setup", {"password": PASSWORD})
        address = f"127.0.0.1:{link}"

        step("Nothing shows or listens until it is turned on")
        check(lead.api("GET", "/session")["machines"] is False, "Machines shows before it is on")
        check(stranger(link, None) is None, "the worker listens before anyone asked")
        pair(lead, address, "123456", expect=409)
        lead.api("PUT", "/pool", {"on": True})
        check(lead.api("GET", "/session")["machines"] is True, "Machines doesn't show")

        step("A wrong code is refused, and five of them end it")
        code = worker.api("POST", "/pool/join")["code"]
        wrong = f"{(int(code) + 1) % 1000000:06}"
        for _ in range(5):
            pair(lead, address, wrong, expect=400)
        pair(lead, address, code, expect=(400, 502))

        step("A code for halOS Nexus doesn't pair a lead")
        code = worker.api("POST", "/pool/join?for=nexus")["code"]
        check(worker.api("GET", "/pool")["code_for_nexus"], "the code doesn't say what it is for")
        refused = pair(lead, address, code, expect=400)
        check("halOS Nexus" in refused["error"], f"{refused}")
        worker.api("DELETE", "/pool/join")

        step("Pair with a new code")
        code = worker.api("POST", "/pool/join")["code"]
        p = pair(lead, address, code)
        check(len(p["workers"]) == 1 and p["workers"][0]["online"], f"after pairing: {p}")
        id_ = p["workers"][0]["id"]
        check(worker.api("GET", "/pool")["works_for"], "the worker doesn't know its lead")
        check(worker.api("GET", "/pool")["code"] is None, "the code is still there")

        step("A stranger gets nothing")
        check(stranger(link, None) is None, "a connection without a certificate got through")
        got = stranger(link, certificate(tmp))
        check(got is None, f"a stranger was answered {got}")

        step("The lead can't ask for more than the list")
        for method, path in (("GET", "ssh"), ("PUT", "engines/halogen/config"), ("POST", "keys")):
            lead.api(method, f"/pool/workers/{id_}/do/{path}", {} if method != "GET" else None, expect=404)

        def on(path):
            return f"/pool/workers/{id_}/do/{path}"

        step("Download a model on the worker, and start it")
        models = lead.api("GET", on("models"))["recommended"]
        pick = min((m for m in models if m["format"] == "native" and m["estimate"]["verdict"] != "too_big"), key=lambda m: m["download"])
        lead.api("POST", on("models/download"), {"catalog": pick["id"]})
        wait("the download", lambda: any(m["id"] == pick["id"] for m in lead.api("GET", on("models"))["installed"]), 180)
        lead.api("POST", on(f"engines/{pick['engine']}/use"), {"model": pick["id"]})
        w = wait("the worker's model", lambda: (x := lead.api("GET", "/pool")["workers"][0])["state"] == "running" and x["model_name"] and x, 90)
        name = w["model_name"]

        step("A request through the lead is answered by the worker, and counted on the lead")
        key = lead.api("POST", "/keys", {"name": "app", "kind": "user"})["secret"]
        listed = [m["id"] for m in json.loads(lead.raw("GET", "/v1/models", headers={"Authorization": "Bearer " + key}).read())["data"]]
        check(name in listed, f"the lead lists {listed}, not {name}")
        status, answer = chat(lead, name, key)
        check(status == 200 and answer["choices"][0]["message"], f"chat: {status} {answer}")
        counted = lambda c: sum(r["requests"] for r in c.api("GET", "/usage?range=all")["rows"] if r["kind"] == "key")
        wait("the tokens", lambda: counted(lead) == 1, 10)
        worker_total = worker.api("GET", "/usage?range=all")["total"]
        check(not worker_total.get("requests"), f"the worker counted too: {worker_total}")
        limited = lead.api("POST", "/keys", {"name": "limited", "kind": "user", "limit": {"tokens": 100000, "every": "day"}})["secret"]
        r = lead.raw("POST", "/v1/chat/completions", {"model": name, "messages": [{"role": "user", "content": "hi"}]}, {"Authorization": "Bearer " + limited})
        r.read()
        check(r.status == 200 and r.headers["x-halos-limit-used-percent"] == "0", f"the limit warning through a worker: {r.status} {r.headers}")

        step("The worker's own apps are told to use the lead")
        own = worker.api("POST", "/keys", {"name": "app", "kind": "user"})["secret"]
        status, answer = chat(worker, name, own)
        check(status == 503 and "works for" in answer["error"], f"{status} {answer}")

        step("A worker that is off is said so")
        wr.stop()
        wait("the lead to notice", lambda: not lead.api("GET", "/pool")["workers"][0]["online"], 30)
        status, answer = chat(lead, name, key)
        check(status == 503 and "doesn't answer" in answer["error"], f"{status} {answer}")

        step("It comes back by itself")
        wr = Run(**worker_env)
        runs.append(wr)
        wr.start()
        worker = Client(wr.base)
        worker.api("POST", "/login", {"name": "halos_admin", "password": PASSWORD})
        wait("the worker", lambda: lead.api("GET", "/pool")["workers"][0]["online"], 30)
        # The stand-in's container ends with its run.sh. A real machine starts its engine itself.
        lead.api("POST", on(f"engines/{pick['engine']}/start"), {})
        wait("its model", lambda: lead.api("GET", "/pool")["workers"][0]["state"] == "running", 90)
        status, answer = chat(lead, name, key)
        check(status == 200, f"{status} {answer}")

        step("A lead at another address is refused until the worker allows it")
        wr.stop()
        kept = os.path.join(tmp, "worker", "state", "link.json")
        with open(kept) as f:
            d = json.load(f)
        d["lead"]["address"] = "127.0.0.9"
        d["lead"]["name"] = "an-old-name"
        with open(kept, "w") as f:
            json.dump(d, f)
        wr = Run(**worker_env)
        runs.append(wr)
        wr.start()
        worker = Client(wr.base)
        worker.api("POST", "/login", {"name": "halos_admin", "password": PASSWORD})
        moved = wait("the worker to see the new address", lambda: (x := worker.api("GET", "/pool"))["new_address"] and x, 30)
        check(not lead.api("GET", "/pool")["workers"][0]["online"], "it answered all the same")
        worker.api("POST", "/pool/allow", {"address": "10.0.0.1"}, expect=409)
        worker.api("POST", "/pool/allow", {"address": moved["new_address"]})
        wait("the lead to get through", lambda: lead.api("GET", "/pool")["workers"][0]["online"], 30)
        wait("the lead's name", lambda: worker.api("GET", "/pool")["works_for"] == socket.gethostname(), 30)

        lead.api("POST", on(f"engines/{pick['engine']}/start"), {})
        wait("its model", lambda: lead.api("GET", "/pool")["workers"][0]["state"] == "running", 90)

        step("A new address for the worker is taken only if the worker answers there")
        lead.api("PUT", f"/pool/workers/{id_}", {"address": f"127.0.0.1:{free_port()}"}, expect=400)
        lead.api("PUT", f"/pool/workers/{id_}", {"address": address})

        step("A worker that was renamed is found at the address it last had")
        lr.stop()
        kept = os.path.join(tmp, "lead", "state", "link.json")
        with open(kept) as f:
            d = json.load(f)
        check(d["workers"][0]["last_ip"] == address, f"the lead wrote down {d['workers'][0]}")
        d["workers"][0].update(name="an-old-name", address=f"an-old-name.local:{link}")
        with open(kept, "w") as f:
            json.dump(d, f)
        lr = Run(**lead_env)
        runs.append(lr)
        lr.start()
        lead = Client(lr.base)
        lead.api("POST", "/login", {"name": "halos_admin", "password": PASSWORD})
        found = wait("the worker", lambda: (x := lead.api("GET", "/pool")["workers"][0])["online"] and x, 60)
        check(found["name"] == socket.gethostname() and "an-old-name" not in found["address"], f"{found}")

        step("A worker renamed on its own page keeps its link, and the lead learns the name")
        worker.api("PUT", "/network/name", {"name": "attic"})
        wait("the new name", lambda: (x := lead.api("GET", "/pool")["workers"][0])["name"] == "attic" and x["online"], 60)

        step("A lead can't ask for what only halOS Nexus may")
        lead_files = identity(os.path.join(tmp, "lead"), tmp)
        for path in NEXUS_ONLY:
            check(as_lead(link, lead_files, path) == 403, f"a lead got {path}")

        step("Connected to halOS Nexus instead, its own keys are refused")
        worker.api("POST", "/users", {"name": "sam", "password": PASSWORD, "role": "admin"})
        sam = Client(wr.base)
        sam.api("POST", "/login", {"name": "sam", "password": PASSWORD})
        invite = worker.api("POST", "/invites", {"days": 1})["code"]
        wr.stop()
        kept = os.path.join(tmp, "worker", "state", "link.json")
        with open(kept) as f:
            d = json.load(f)
        # What pairing writes down when halOS Nexus asks, which has a test of its own.
        d["lead"]["nexus"] = True
        with open(kept, "w") as f:
            json.dump(d, f)
        wr = Run(**worker_env)
        runs.append(wr)
        wr.start()
        worker = Client(wr.base)
        worker.api("POST", "/login", {"name": "halos_admin", "password": PASSWORD})
        shown = worker.api("GET", "/pool")
        check(shown["works_for"] is None and shown["nexus"] == socket.gethostname(), f"{shown}")
        check(worker.api("GET", "/session")["works_for"] is None, "it still calls itself a worker")
        worker.api("POST", "/pool/join", expect=409)
        wait("the lead to get through", lambda: lead.api("GET", "/pool")["workers"][0]["online"], 30)
        lead.api("POST", on(f"engines/{pick['engine']}/start"), {})
        wait("its model", lambda: lead.api("GET", "/pool")["workers"][0]["state"] == "running", 90)
        for path in NEXUS_ONLY:
            check(as_lead(link, lead_files, path) == 200, f"Nexus didn't get {path}")

        step("Nexus copies a model to it from its own storage")
        library(link, lead_files, wr.hf, os.path.join(tmp, "worker", "models"))
        status, answer = chat(worker, name, own)
        check(status == 403 and "halOS Nexus" in answer["error"], f"its own key still works: {status} {answer}")
        status, answer = chat(lead, name, key)
        check(status == 200, f"and through the link: {status} {answer}")

        step("While Nexus manages it, only halos_admin signs in")
        sam.base = wr.base
        sam.api("GET", "/chats", expect=401)
        refused = sam.api("POST", "/login", {"name": "sam", "password": PASSWORD}, expect=403)
        check("halOS Nexus" in refused["error"], f"{refused}")
        sam.api("POST", "/invite/accept", {"code": invite, "name": "kim", "password": PASSWORD}, expect=403)
        check("kim" not in str(worker.api("GET", "/users")), "the refused invite made an account")
        check(sam.api("GET", "/session")["nexus"] == "", "a visitor is told which Nexus")
        check(worker.api("GET", "/session")["nexus"] == socket.gethostname(), "halos_admin isn't told")

        step("It leaves, with its password")
        worker.api("POST", "/pool/leave", {"password": "not this one"}, expect=(400, 401, 403))
        worker.api("POST", "/pool/leave", {"password": PASSWORD})
        check(stranger(link, None) is None, "the worker still listens")
        check(not os.path.exists(os.path.join(tmp, "worker", "models", ".nexus")), "what half arrived from Nexus stayed")
        wait("the lead to notice", lambda: not lead.api("GET", "/pool")["workers"][0]["online"], 30)
        status, answer = chat(worker, name, own)
        check(status == 200, f"its own keys again: {status} {answer}")
        sam.api("GET", "/chats")
        sam.api("POST", "/login", {"name": "sam", "password": PASSWORD})

        step("The lead removes it and turns the feature off")
        lead.api("PUT", "/pool", {"on": False}, expect=409)
        gone = lead.api("DELETE", f"/pool/workers/{id_}")
        check(gone["not_told"] == "attic" and not gone["workers"], f"removing a machine that didn't hear it: {gone}")
        lead.api("PUT", "/pool", {"on": False})
        print("passed")
    except Failed as e:
        for r in runs:
            print("---", r.base, *r.lines[-15:], sep="")
        raise SystemExit(f"FAILED: {e}")
    finally:
        for r in runs:
            r.stop()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()

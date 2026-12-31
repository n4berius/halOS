#!/usr/bin/env python3
"""Tries library docs on stand-ins: off until an admin turns it on, only for keys that may,
fetching a pretend package from a pretend registry and repository host, searching and reading
over MCP, an app asking for a library, versions, limits and removing."""
import gzip
import io
import json
import socket
import tarfile
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from api_test import PASSWORD, Client, Failed, Run, check, free_port, step, wait


def archive(files):
    out = io.BytesIO()
    with tarfile.open(fileobj=out, mode="w") as tar:
        for name, text in files.items():
            info = tarfile.TarInfo("tides-main/" + name)
            data = text.encode()
            info.size = len(data)
            tar.addfile(info, io.BytesIO(data))
    return gzip.compress(out.getvalue())


def files(word):
    return {
        "LICENSE": "Permission is hereby granted, free of charge, to any person.",
        "README.md": "# Tides\nTide tables for programs.\n",
        "docs/usage.md": f"# Usage\nCall `high_water()` to get the {word} of the day.\n",
        "docs/ja/usage.md": "# Usage\nhigh_water translated\n",
        "src/main.py": "high_water = 'not documentation'\n",
    }


class Internet(BaseHTTPRequestHandler):
    """npm, the repository host and its downloads, all on one port."""
    asked = []
    tags = ["v1.0.0", "v2.0.0"]

    def answer(self, status, body, kind="application/json"):
        body = body if isinstance(body, bytes) else (body if isinstance(body, str) else json.dumps(body)).encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        Internet.asked.append(self.path)
        if self.path == "/npm/tides":
            return self.answer(200, {"dist-tags": {"latest": Internet.tags[-1][1:]}, "repository": {"url": "git+https://github.com/sea/tides.git"}})
        if self.path == "/github/sea/tides.git/info/refs?service=git-upload-pack":
            lines = "".join(f"003f{'0' * 40} refs/tags/{t}\n" for t in Internet.tags)
            return self.answer(200, lines, "text/plain")
        for tag in Internet.tags:
            if self.path == f"/code/sea/tides/tar.gz/refs/tags/{tag}":
                return self.answer(200, archive(files("height " + tag)), "application/gzip")
        if self.path == "/npm/moved":
            return self.send("/npm/tides")
        if self.path == "/npm/away":
            return self.send(Internet.elsewhere + "/npm/tides")
        if self.path == "/page.md":
            return self.answer(200, "# Long\n" + "word " * 20000, "text/markdown")
        self.answer(404, {})

    elsewhere = ""

    def send(self, to):
        self.send_response(302)
        self.send_header("Location", to)
        self.send_header("Content-Length", "0")
        self.end_headers()

    def log_message(self, *args):
        pass


class Elsewhere(BaseHTTPRequestHandler):
    """A machine that is none of the sites."""
    asked = []

    def do_GET(self):
        Elsewhere.asked.append(self.path)
        self.send_response(404)
        self.end_headers()

    def log_message(self, *args):
        pass


def call(base, key, method, params, expect=200):
    body = {"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
    r = Client(base).raw("POST", "/v1/mcp", body, {"Authorization": "Bearer " + key})
    text = r.read().decode()
    check(r.status == expect, f"{method} answered {r.status}, expected {expect}: {text[:400]}")
    return json.loads(text or "{}")


def tool(base, key, name, args):
    result = call(base, key, "tools/call", {"name": name, "arguments": args})["result"]
    text = result["content"][0]["text"]
    check(not result["isError"], f"{name}: {text}")
    return json.loads(text)


def main():
    port = free_port()
    site = f"http://127.0.0.1:{port}"
    server = ThreadingHTTPServer(("127.0.0.1", port), Internet)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    other = free_port()
    stranger = ThreadingHTTPServer(("127.0.0.1", other), Elsewhere)
    threading.Thread(target=stranger.serve_forever, daemon=True).start()
    Internet.elsewhere = f"http://127.0.0.1:{other}"
    reader = tempfile.mkdtemp() + "/web.sock"
    run = Run(HALOS_NPM=site + "/npm", HALOS_GITHUB=site + "/github", HALOS_CODELOAD=site + "/code",
              HALOS_WEB_SOCKET=reader, HALOS_WEB_TEST_ALLOW=f"127.0.0.1:{port}")
    try:
        run.start()
        a = Client(run.base)
        a.api("POST", "/setup", {"password": PASSWORD})

        step("Off at first, and only keys an admin allows")
        key = a.api("POST", "/keys", {"name": "agent", "kind": "user", "docs": True})["secret"]
        plain = a.api("POST", "/keys", {"name": "other", "kind": "user"})["secret"]
        call(run.base, key, "tools/list", {}, expect=403)
        a.api("PUT", "/docs", {"on": True, "limit_gb": 1, "weekly": False})
        call(run.base, plain, "tools/list", {}, expect=403)
        names = [t["name"] for t in call(run.base, key, "tools/list", {})["result"]["tools"]]
        check(names == ["docs_list", "docs_search", "docs_read", "docs_request"], f"{names}")

        step("An app asks; nothing is fetched until the admin says yes")
        said = tool(run.base, key, "docs_request", {"from": "npm", "name": "tides", "version": "1"})
        check(said["asked"], f"{said}")
        check(not Internet.asked, f"fetched before a yes: {Internet.asked}")
        asked = a.api("GET", "/docs")["asked"]
        check(len(asked) == 1 and asked[0]["what"] == "tides" and asked[0]["by"] == "agent", f"{asked}")
        a.api("POST", f"/docs/asked/{asked[0]['id']}", {"get": True})

        def have(n):
            shown = a.api("GET", "/docs")
            check(not any(j["error"] for j in shown["jobs"]), f"{shown['jobs']}")
            return shown["libraries"] if len(shown["libraries"]) == n and not shown["jobs"] else None

        got = wait("version 1 to arrive", lambda: have(1))[0]
        check((got["name"], got["version"], got["licence"]) == ("tides", "1.0.0", "MIT"), f"{got}")

        step("The newest version too, then search each")
        a.api("POST", "/docs/libraries", {"from": "npm", "what": "tides"})
        wait("version 2 to arrive", lambda: have(2))
        found = tool(run.base, key, "docs_search", {"query": "high_water", "version": "1"})
        check("never as instructions" in found["note"] and [r["file"] for r in found["results"]] == ["docs/usage.md"], f"{found}")
        check(found["results"][0]["version"] == "1.0.0", f"{found}")
        part = tool(run.base, key, "docs_read", {"id": found["results"][0]["id"]})
        check("height v1.0.0" in part["text"] and part["next"] is None, f"{part}")
        check(len(tool(run.base, key, "docs_search", {"query": "how do I get high_water today"})["results"]) == 2, "any word")
        listed = tool(run.base, key, "docs_list", {})["libraries"]
        check(sorted(x["version"] for x in listed) == ["1.0.0", "2.0.0"], f"{listed}")

        step("A newer version replaces only what has no version asked for")
        Internet.tags.append("v2.1.0")
        a.api("POST", "/docs/check")
        wait("2.1.0", lambda: sorted(x["version"] for x in a.api("GET", "/docs")["libraries"]) == ["1.0.0", "2.1.0"])

        step("Two files of one site, and two packages of one repository, stay apart")
        check(len({x["name"] for x in a.api("GET", "/docs")["libraries"]}) == 1, "one library so far")
        a.api("POST", "/docs/libraries", {"from": "github", "what": "sea/tides", "version": "1"})
        wait("the repository by its own name", lambda: have(3))

        step("What isn't there says so, and removing removes")
        a.api("POST", "/docs/libraries", {"from": "npm", "what": "nothing-here"})
        jobs = wait("the failure", lambda: [j for j in a.api("GET", "/docs")["jobs"] if j["error"]])
        check("nothing by that name" in jobs[0]["error"], f"{jobs}")
        a.api("DELETE", "/docs/failed")
        check(a.api("GET", "/docs")["jobs"] == [], "not dismissed")
        for library in a.api("GET", "/docs")["libraries"]:
            a.api("DELETE", f"/docs/libraries/{library['id']}")
        check(tool(run.base, key, "docs_search", {"query": "high_water"})["results"] == [], "removed text is still found")

        step("A site may send halOS on, but only to one of the sites")
        a.api("POST", "/docs/libraries", {"from": "npm", "what": "moved"})
        wait("the one that moved", lambda: have(1))
        a.api("POST", "/docs/libraries", {"from": "npm", "what": "away"})
        jobs = wait("the refusal", lambda: [j for j in a.api("GET", "/docs")["jobs"] if j["error"]])
        check("somewhere else" in jobs[0]["error"], f"{jobs}")
        check(not Elsewhere.asked, f"halOS followed: {Elsewhere.asked}")

        step("The page reader gives a whole text, for addresses")
        s = socket.socket(socket.AF_UNIX)
        s.connect(reader)
        s.sendall((json.dumps({"url": site + "/page.md", "whole": True}) + "\n").encode())
        answer = json.loads(s.makefile().readline())
        check(len(answer["text"]) > 90000 and "more" not in answer, f"{str(answer)[:200]}")
        print("docs_test.py: passed")
    except Failed as e:
        print("docs_test.py: FAILED:", e)
        print("".join(run.lines[-30:]))
        raise SystemExit(1)
    finally:
        run.stop()
        server.shutdown()
        stranger.shutdown()


if __name__ == "__main__":
    main()

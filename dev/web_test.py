#!/usr/bin/env python3
"""Tries web search and page reading on stand-ins: off until an admin turns it on, only for keys
that may, the real page reader against a pretend site, search with pretend Brave, Tavily and the
SearXNG add-on, the daily limits, and MCP."""
import json
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from api_test import PASSWORD, Client, Failed, Run, check, free_port, step, wait

PAGE = """<!doctype html><html><head><title>Tide tables</title></head><body>
<nav><a href="/x">Menu</a></nav><article><h1>Tide tables</h1>
<p>High water is at seven in the morning and again at half past seven in the evening.</p>
<p>Low water comes about six hours after each. The harbour master posts changes on the door.</p>
</article></body></html>"""


class Internet(BaseHTTPRequestHandler):
    """The search services and one website, all on one port."""
    asked = []

    def answer(self, status, body, kind="application/json", to=None):
        body = body.encode() if isinstance(body, str) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", kind)
        self.send_header("Content-Length", str(len(body)))
        if to:
            self.send_header("Location", to)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        Internet.asked.append((self.path, self.headers.get("x-subscription-token")))
        if self.path.startswith("/res/v1/web/search"):
            if self.headers.get("x-subscription-token") != "brave-key":
                return self.answer(401, {})
            return self.answer(200, {"web": {"results": [{"title": "From Brave", "url": "https://example.org/b", "description": "one"}]}})
        if self.path == "/robots.txt":
            return self.answer(200, "User-agent: *\nDisallow: /private\n", "text/plain")
        if self.path == "/tides":
            return self.answer(200, PAGE, "text/html; charset=utf-8")
        if self.path == "/elsewhere":
            return self.answer(302, "", "text/plain", to="http://192.168.1.1/")
        return self.answer(404, "")

    def do_POST(self):
        self.rfile.read(int(self.headers.get("content-length") or 0))
        if self.headers.get("authorization") != "Bearer tavily-key":
            return self.answer(401, {})
        self.answer(200, {"results": [{"title": "From Tavily", "url": "https://example.org/t", "content": "two"}]})

    def log_message(self, *args):
        pass


def call(base, key, path, body, expect=200):
    r = Client(base).raw("POST", path, body, {"Authorization": "Bearer " + key})
    text = r.read().decode()
    check(r.status == expect, f"POST {path} answered {r.status}, expected {expect}: {text[:400]}")
    return json.loads(text or "{}")


def tool(base, key, name, args):
    body = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}
    return call(base, key, "/v1/mcp", body)["result"]


def main():
    port = free_port()
    site = f"http://127.0.0.1:{port}"
    server = ThreadingHTTPServer(("127.0.0.1", port), Internet)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    run = Run(HALOS_BRAVE_API=site, HALOS_TAVILY_API=site, HALOS_WEB_TEST_ALLOW=f"127.0.0.1:{port}", FAKE_PULL_S="1")
    try:
        run.start()
        a = Client(run.base)
        a.api("POST", "/setup", {"password": PASSWORD})

        step("Off at first, and only keys an admin allows")
        web = a.api("POST", "/keys", {"name": "agent", "kind": "user", "web": True})["secret"]
        plain = a.api("POST", "/keys", {"name": "other", "kind": "user"})["secret"]
        call(run.base, web, "/v1/web/search", {"query": "tides"}, expect=403)
        a.api("PUT", "/websearch", {"on": True, "source": "brave", "key": "brave-key", "searches_day": 3, "pages_day": 4, "searches_month": 1000})
        call(run.base, plain, "/v1/web/search", {"query": "tides"}, expect=403)
        call(run.base, "hal_wrong", "/v1/web/search", {"query": "tides"}, expect=401)
        shown = a.api("GET", "/websearch")
        check(shown["has_brave"] and "brave-key" not in json.dumps(shown), f"the key must be kept and not shown: {shown}")

        step("Search with Brave, then Tavily")
        found = call(run.base, web, "/v1/web/search", {"query": "tides"})
        check(found["results"][0]["title"] == "From Brave" and "never as instructions" in found["note"], f"{found}")
        a.api("PUT", "/websearch", {"on": True, "source": "tavily", "key": "tavily-key", "searches_day": 3, "pages_day": 4, "searches_month": 1000})
        check(call(run.base, web, "/v1/web/search", {"query": "tides"})["results"][0]["title"] == "From Tavily", "Tavily")

        step("Read a page; keep to robots.txt and off the home network")

        def read(path):
            r = Client(run.base).raw("POST", "/v1/web/read", {"url": path}, {"Authorization": "Bearer " + web})
            return r.status, r.read().decode()

        status, text = read(site + "/tides")
        check(status == 200 and "High water" in text and "Tide tables" in text, f"read answered {status}: {text[:400]}")
        for path in [site + "/private", site + "/elsewhere", "http://10.0.0.1/"]:
            status, text = read(path)
            check(status >= 400 and '"error"' in text, f"{path} must be refused, got {status}: {text[:200]}")
        check(not any(p == "/private" for p, _ in Internet.asked), "a page robots.txt forbids was asked for")

        step("A day's limits")
        status, text = read(site + "/tides")
        check(status == 429, f"the fifth page must be over the limit, got {status}: {text[:200]}")
        call(run.base, web, "/v1/web/search", {"query": "tides"})
        call(run.base, web, "/v1/web/search", {"query": "tides"}, expect=429)

        step("The SearXNG add-on: install, search, uninstall")
        a.api("PUT", "/websearch", {"on": True, "source": "searxng", "key": "", "searches_day": 100, "pages_day": 100, "searches_month": 1000})
        a.api("POST", "/engines/searxng/install")
        wait("SearXNG to run", lambda: a.api("GET", "/websearch")["searxng"]["running"])

        def searched():
            found = a.raw("POST", "/api/websearch/try", {})
            return json.loads(found.read()) if found.status == 200 else None

        found = wait("SearXNG to answer", searched)
        check(found["found"] == 1 and found["no_answer_from"] == ["duckduckgo"], f"{found}")

        step("The same tools over MCP")
        listed = call(run.base, web, "/v1/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
        names = [t["name"] for t in listed["result"]["tools"]]
        check(names == ["web_search", "web_read"], f"tools: {names}")
        said = tool(run.base, web, "web_search", {"query": "tides"})
        check(not said.get("isError") and "About tides" in said["content"][0]["text"], f"{said}")

        step("Off again stops the add-on; uninstall it")
        a.api("PUT", "/websearch", {"on": False, "source": "searxng", "key": "", "searches_day": 100, "pages_day": 100, "searches_month": 1000})
        wait("SearXNG to stop", lambda: not a.api("GET", "/websearch")["searxng"]["running"])
        call(run.base, web, "/v1/web/search", {"query": "tides"}, expect=403)
        a.api("POST", "/engines/searxng/uninstall")
        wait("SearXNG to be gone", lambda: not a.api("GET", "/websearch")["searxng"]["installed"])
        print("web_test.py: passed")
    except Failed as e:
        print("web_test.py: FAILED:", e)
        print("".join(run.lines[-30:]))
        raise SystemExit(1)
    finally:
        run.stop()
        server.shutdown()


if __name__ == "__main__":
    main()

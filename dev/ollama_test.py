#!/usr/bin/env python3
"""Ollama's API, which halOS speaks for apps that know only that one, on the stand-ins.

  dev/ollama_test.py            starts dev/run.sh on free ports, tests, stops it

It sends what Home Assistant's Ollama integration and Ollama's own client libraries send.
"""
import json
import sys

from api_test import Client, Failed, Run, Test, check, step, wait


class Ollama:
    """An app: an address, maybe a key, and no browser."""

    def __init__(self, base, key=None):
        self.c = Client(base)
        self.headers = {"Authorization": "Bearer " + key} if key else {}

    def call(self, method, path, body=None, expect=200):
        r = self.c.raw(method, path, body, self.headers)
        text = r.read().decode()
        check(r.status == expect, f"{method} {path} answered {r.status}, not {expect}: {text[:400]}")
        try:
            d = json.loads(text) if text else {}
        except ValueError:
            return text
        if expect >= 400:
            check(isinstance(d.get("error"), str) and d["error"], f"{method} {path}: an error is {{error: text}}, got {text[:200]}")
        return d

    def lines(self, path, body):
        """A streamed answer: its JSON lines."""
        r = self.c.raw("POST", path, body, self.headers)
        kind = r.headers.get("Content-Type", "")
        check(r.status == 200 and "ndjson" in kind, f"{path} answered {r.status} {kind}")
        all_ = [json.loads(x) for x in r if x.strip()]
        check(all_ and all_[-1].get("done") and not any("error" in x for x in all_), f"{path}: {all_[-3:]}")
        return all_


def run(test):
    test.setup()
    test.download()
    a = test.admin
    a.api("POST", "/engines/halogen/use", {"model": test.model["id"]})
    test.running()
    made = a.api("POST", "/keys", {"name": "home assistant", "kind": "user"})
    key, key_id = made["secret"], made["key"]["id"]
    base = test.base
    app = Ollama(base, key)

    step("Without a key nothing answers, also not for the signed-in browser")
    Ollama(base).call("GET", "/api/tags", expect=401)
    a.api("GET", "/tags", expect=401)
    Ollama(base, "hal_wrong").call("GET", "/api/tags", expect=401)
    Ollama(base).call("GET", "/ollama/hal_wrong/api/tags", expect=401)
    check(Ollama(base).call("GET", "/ollama") == "Ollama is running", "what Ollama says of itself")

    step("The list of models, with the key in a header and in the address")
    tags = app.call("GET", "/api/tags")["models"]
    name = tags[0]["model"]
    check(tags[0]["name"] == name and tags[0]["modified_at"] and tags[0]["digest"], f"tags: {tags}")
    for no_header in (Ollama(base).call("GET", f"/ollama/{key}/api/tags"), app.call("GET", "/ollama/api/tags")):
        check([m["model"] for m in no_header["models"]] == [m["model"] for m in tags], "the same list everywhere")
    check(app.call("GET", "/api/version")["version"], "version")
    ps = app.call("GET", "/api/ps")["models"]
    check([m["model"] for m in ps] == [name] and ps[0]["context_length"] > 0, f"ps: {ps}")
    show = app.call("POST", "/api/show", {"model": name + ":latest"})
    arch = show["model_info"]["general.architecture"]
    check("completion" in show["capabilities"] and show["model_info"][arch + ".context_length"] > 0, f"show: {show}")
    app.call("POST", "/api/show", {"model": "nothing"}, expect=404)

    step("A chat, whole and streamed, as Home Assistant sends it")
    ask = {"model": name, "messages": [{"role": "system", "content": "Be short."}, {"role": "user", "content": "Hi there"}],
           "keep_alive": "-1s", "options": {"num_ctx": 8192}, "think": False}
    whole = app.call("POST", "/api/chat", {**ask, "stream": False})
    check(whole["done"] and whole["message"]["content"] and whole["prompt_eval_count"] > 0 and whole["eval_count"] > 0, f"chat: {whole}")
    lines = app.lines("/api/chat", ask)
    check("".join(x["message"]["content"] for x in lines).startswith("Hello") and lines[-1]["eval_count"] > 0, f"stream: {lines[-2:]}")
    keyed = Ollama(base).lines(f"/ollama/{key}/api/chat", ask)
    check(keyed[-1]["done_reason"] == "stop", "the address with the key chats too")
    check(app.call("POST", "/api/generate", {"model": name, "prompt": "Hi", "stream": False})["response"], "generate")
    check("".join(x["response"] for x in app.lines("/api/generate", {"model": name, "prompt": "Hi"})), "generate, streamed")

    step("The chat of an app that uses Ollama's /v1, such as Copilot in VS Code")
    body = {"model": name, "messages": [{"role": "user", "content": "Hi"}]}
    for address in (f"/ollama/{key}/v1", "/ollama/v1"):
        headers = app.headers if address == "/ollama/v1" else {"Authorization": "Bearer "}
        r = Client(base).raw("POST", address + "/chat/completions", body, headers)
        check(r.status == 200 and json.loads(r.read())["choices"][0]["message"]["content"], f"{address}: {r.status}")
    for path in ("/api/tags", "/ollama/v1/models"):
        for headers in ({}, {"Authorization": "Basic eDp5"}):
            check(a.raw("GET", path, headers=headers).status == 401, f"{path} {headers}: the browser's sign-in doesn't count")

    step("The empty request that loads a model changes nothing")
    for path in ("/api/chat", "/api/generate"):
        d = app.call("POST", path, {"model": name, "keep_alive": 0})
        check(d["done"] and d["done_reason"] == "unload", f"{path}: {d}")
    check(test.engine()["state"] == "running", "an app can't stop the engine")

    step("Its use is counted as the key's")
    wait("the use", lambda: next(k for k in a.api("GET", "/keys") if k["id"] == key_id)["tokens_month"], 10)

    step("An app can't download, delete or make models")
    check(app.call("POST", "/api/pull", {"model": name, "stream": False})["status"] == "success", "a model that is here counts as pulled")
    app.call("POST", "/api/pull", {"model": "llama9:8b"}, expect=403)
    for method, path in (("DELETE", "/api/delete"), ("POST", "/api/create"), ("POST", "/api/copy"), ("POST", "/api/push"), ("POST", "/api/blobs/sha256:00")):
        app.call(method, path, {"model": name}, expect=403)
    check([m["model"] for m in app.call("GET", "/api/tags")["models"]] == [m["model"] for m in tags], "the model is still here")

    step("A limit counts here too, and says so as Ollama would")
    small = a.api("POST", "/keys", {"name": "small", "kind": "user", "limit": {"tokens": 5, "every": "day"}})["secret"]
    little = Ollama(base, small)
    little.call("POST", "/api/chat", {**ask, "stream": False})
    wait("the limit", lambda: little.c.raw("POST", "/api/chat", {**ask, "stream": False}, little.headers).status == 429, 10, 1)
    little.call("POST", "/api/chat", ask, expect=429)

    step("A sleeping model wakes for a chat")
    a.api("PUT", "/sleep", {"minutes": 5})
    wait("sleep", lambda: test.engine()["state"] == "asleep", 30, 1)
    check(app.call("GET", "/api/ps")["models"] == [] and test.engine()["state"] == "asleep", "looking doesn't wake it")
    check(app.call("GET", "/api/tags")["models"], "the list while it sleeps")
    lines = app.lines("/api/chat", ask)
    check("".join(x["message"]["content"] for x in lines), "the woken model answered nothing")


def main():
    code, run_ = 1, None
    try:
        run_ = Run()
        run_.start()
        run(Test(run_.base, run_.hf, None))
        print("\nAll passed.")
        code = 0
    except Failed as e:
        print("\nFAILED:", e)
        if run_:
            print("".join(run_.lines[-30:]))
    finally:
        if run_:
            run_.stop()
    return code


if __name__ == "__main__":
    sys.exit(main())

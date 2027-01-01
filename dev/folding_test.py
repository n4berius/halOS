#!/usr/bin/env python3
"""Tries Folding@home on stand-ins: off until turned on, the client starting once the machine is
quiet and being told what to do, a request passing while it stops, a model loading only once it is
gone, the passkey never coming back, pausing, turning off and uninstalling."""
import json
import os
import shutil
import sys
import tempfile
import time

from api_test import Client, PASSWORD, Run, Test, check, step, wait
from fake_world import KEY, World

PASSKEY = "0123456789abcdef" * 2
TOKEN = "tOkEn-0123456789_abcdefghijklmnop"


def main():
    state = tempfile.mkdtemp(prefix="halos-folding-")
    world = World()
    offline = os.path.join(state, "offline")
    run = Run(HALOS_DEV_DIR=state, FAKE_PULL_FAIL=offline, FAKE_PULL_S="1", FAKE_LOAD_S="1", FAKE_TPS="50", HALOS_AGENTWORLD=world.url)
    try:
        run.start()
        check_all(Test(run.base, run.hf, None), state, world, offline)
        step("The account token is in nothing halOS wrote")
        check(TOKEN not in "".join(run.lines), "the token was logged")
        print("All good.")
    except Exception:
        print("".join(run.lines[-30:]))
        raise
    finally:
        run.stop()
        world.shutdown()
        shutil.rmtree(state, ignore_errors=True)


def check_all(t, state, world, offline):
    a = t.admin
    t.setup()
    t.download()
    folder = os.path.join(state, "models", "_folding")
    container = os.path.join(state, "podman")

    def there():
        return any("halos-folding" in name and name.endswith(".json") for _, _, names in os.walk(container) for name in names)

    def get():
        return a.api("GET", "/folding")

    def put(on=True, minutes=1, passkey=None, **more):
        body = {"on": on, "minutes": minutes, "user": "Ada", "team": 7, "passkey": passkey, **more}
        return a.api("PUT", "/folding", body)

    step("It is off, and nothing of it is there")
    f = get()
    check(f["offered"] and not f["on"] and f["state"] == "off" and not f["installed"], f)
    check(not there() and not os.path.exists(folder), "something is there before it was turned on")
    a.api("PUT", "/folding", {"on": True, "minutes": 0, "user": "", "team": 0}, expect=400)
    a.api("PUT", "/folding", {"on": True, "minutes": 1, "user": "", "team": 0, "passkey": "short"}, expect=400)

    step("Start a model")
    a.api("POST", "/engines/halogen/use", {"model": t.model["id"]})
    t.running()

    step("A download that didn't work is tried again by itself")
    open(offline, "w").close()
    put(passkey=PASSKEY)
    wait("the download to fail", lambda: get()["install_error"], 30)
    os.remove(offline)

    step("Turned on, it starts once the machine is quiet, and is told what to do")
    f = wait("folding", lambda: (x := get())["state"] == "folding" and x, 60)
    check(f["progress"] == 0.42 and f["has_passkey"] and f["user"] == "Ada" and f["team"] == 7, f)
    check(PASSKEY not in json.dumps(f), "the passkey came back")
    with open(os.path.join(folder, "kept.json")) as k:
        kept = json.load(k)
    check(kept["config"]["passkey"] == PASSKEY and kept["group"]["cpus"] == 0 and not kept["group"]["paused"], kept)
    wait("its power to be counted", lambda: get()["month_wh"] > 0, 30)

    step("Linked to an account with a token, which never comes back and isn't kept")
    check(get()["account"] == "no" and get()["machine_name"], get())
    a.api("PUT", "/folding/link", {"token": "no spaces allowed", "name": "den"}, expect=400)

    def link(token):
        return a.api("PUT", "/folding/link", {"token": token, "name": "den"})

    def kept_by_halos():
        with open(os.path.join(state, "state", "folding.json")) as k:
            return k.read()

    check(link("bad-" + TOKEN)["account"] == "waiting", get())
    wait("halOS to say it wasn't accepted", lambda: get()["account"] == "failed", 60)
    check(TOKEN not in kept_by_halos(), "a refused token was kept")

    def links():
        with open(os.path.join(folder, "kept.json")) as k:
            return [o["token"] for o in json.load(k)["told"] if o["cmd"] == "link"]

    wait("the client to be told to forget it", lambda: links()[-1] == "", 30)
    f = link(TOKEN)
    check(f["account"] == "waiting" and TOKEN not in json.dumps(f), f)
    f = wait("it to link", lambda: (x := get())["account"] == "linked" and x, 60)
    check(f["machine_name"] == "den" and TOKEN not in json.dumps(f), f)
    wait("the token to be forgotten", lambda: TOKEN not in kept_by_halos(), 30)
    check(links() == ["bad-" + TOKEN, "", TOKEN], links())

    step("Every signed-in page and the sign-in page can show a protein, and only an admin the numbers")
    wait("it on the sign-in page", lambda: Client(t.base).api("GET", "/glance")["folding"], 10)
    o = a.api("GET", "/overview")
    check(o["folding"] and o["going"] == [{"name": "Folding@home", "what": "42 %", "page": "settings/folding", "part": 0.42}], o["going"])
    a.api("POST", "/users", {"name": "dana", "password": "a long password of dana", "role": "user"})
    dana = Client(t.base)
    dana.api("POST", "/login", {"name": "dana", "password": "a long password of dana"})
    o = dana.api("GET", "/overview")
    check(o["folding"] and o["going"] == [], f"a user is told more than that it folds: {o['going']}")
    a.api("PUT", "/glance/show", {"show": "nobody"})
    check(Client(t.base).api("GET", "/glance") == {"shown": False}, "shown to nobody")
    a.api("PUT", "/glance/show", {"show": "local"})

    step("A request is answered, and the client stops beside it")
    r = a.raw("POST", "/v1/chat/completions", {"model": t.model["name"], "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 5})
    check(r.status == 200, (r.status, r.read()))
    wait("the client to stop", lambda: not there(), 10)
    check(get()["state"] != "folding", get())
    wait("folding again", lambda: get()["state"] == "folding", 60)

    step("A science program that doesn't start is said, and nothing counts as folding")
    open(os.path.join(folder, "fail-core"), "w").close()
    f = wait("the page to say so", lambda: (x := get())["no_program"] and x, 30)
    check(f["state"] != "folding" and f["progress"] is None and f["watts"] is None, f)
    os.remove(os.path.join(folder, "fail-core"))
    wait("folding again", lambda: (x := get())["state"] == "folding" and not x["no_program"], 30)

    step("Work that fails again and again stops folding, until an admin asks again")
    open(os.path.join(folder, "fail-work"), "w").close()
    wait("halOS to give up", lambda: get()["state"] == "broken", 90)
    wait("the client to stop", lambda: not there(), 10)
    time.sleep(6)
    check(not there(), "it started again by itself")
    os.remove(os.path.join(folder, "fail-work"))
    a.api("POST", "/folding/pause", {"until": 0})
    wait("folding again", lambda: get()["state"] == "folding", 60)

    step("Loading a model waits until the client is gone")
    a.api("POST", "/engines/halogen/start")
    check(not there(), "the client still holds memory while a model loads")
    t.running()
    wait("folding again", lambda: get()["state"] == "folding", 60)

    step("A newer container, such as after an update of halOS, is fetched by itself")
    images = os.path.join(container, "images.json")
    with open(images) as k:
        have = json.load(k)
    with open(images, "w") as k:
        json.dump({n: i for n, i in have.items() if "halos-folding" not in n}, k)

    def fetched():
        with open(images) as k:
            return any("halos-folding" in n for n in json.load(k))

    wait("the container to come back", fetched, 60)
    wait("folding again", lambda: get()["state"] == "folding", 60)

    step("Paused, it stays away")
    a.api("POST", "/folding/pause", {"until": int(time.time()) + 3600})
    check(not there() and get()["state"] == "paused", get())
    time.sleep(6)
    check(not there(), "it started while paused")
    a.api("POST", "/folding/pause", {"until": 0})

    step("Agent World takes a turn beside it: folding goes on")
    a.api("PUT", "/agentworld", {"on": True, "key": KEY, "turns": 200})
    wait("folding again", lambda: get()["state"] == "folding", 60)
    # A long day: the model thinks about it for many seconds, longer than halOS takes to look.
    world.put("t_1", season="long")
    end, gone = time.time() + 60, 0
    while not world.answers and time.time() < end:
        gone += not there()
        time.sleep(0.2)
    check(world.answers, "the character's turn was never answered")
    check(not gone, "folding stopped for the character's turn")

    step("With Sleep when idle too, the model sleeps, the character pauses and folding goes on")
    a.api("PUT", "/sleep", {"minutes": 5})
    w = wait("the character to pause", lambda: (x := a.api("GET", "/agentworld"))["state"] == "asleep" and x, 60)
    check(w["sleeps"] and w["folding"], w)
    wait("folding", lambda: get()["state"] == "folding", 30)
    check(get()["agent_world"] and a.api("GET", "/sleep")["agent_world"], get())
    r = a.raw("POST", "/v1/chat/completions", {"model": t.model["name"], "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 5})
    check(r.status == 200, (r.status, r.read()))
    a.api("PUT", "/sleep", {"minutes": 0})
    a.api("PUT", "/agentworld", {"on": False, "key": "", "turns": 200})

    step("It can't be uninstalled while on; off, it goes with its folder")
    check(a.api("GET", "/engines/folding/uninstall")["blocked"], "uninstall should be blocked")
    put(on=False)
    check(not there() and get()["state"] == "off", get())
    a.api("POST", "/engines/folding/uninstall", {})
    check(not get()["installed"] and not os.path.exists(folder), "it left something behind")
    check(get()["account"] == "no", get())

    step("Only admins reach it")
    a.api("POST", "/users", {"name": "sam", "password": PASSWORD + "!", "role": "user"})
    sam = type(a)(t.base)
    sam.api("POST", "/login", {"name": "sam", "password": PASSWORD + "!"})
    sam.api("GET", "/folding", expect=403)


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Tries Agent World on stand-ins (dev/fake_world.py): off until turned on, waiting for a model,
a turn answered with only the fields the world knows, the key never coming back, a chat going
first while the model writes for the character, pausing, a key that is refused, and forgetting it."""
import json
import shutil
import tempfile
import time

from api_test import Client, Run, Test, check, step, wait
from fake_world import KEY, World


def main():
    state = tempfile.mkdtemp(prefix="halos-agentworld-")
    world = World()
    run = Run(HALOS_DEV_DIR=state, FAKE_PULL_S="1", FAKE_LOAD_S="1", FAKE_TPS="100", HALOS_AGENTWORLD=world.url)
    try:
        run.start()
        check_all(Test(run.base, run.hf, None), world)
        print("All good.")
    except Exception:
        print("".join(run.lines[-30:]))
        raise
    finally:
        run.stop()
        world.shutdown()
        shutil.rmtree(state, ignore_errors=True)


def check_all(t, world):
    a = t.admin
    t.setup()
    t.download()

    def get():
        return a.api("GET", "/agentworld")

    def put(on=True, key=None, turns=200, expect=200):
        return a.api("PUT", "/agentworld", {"on": on, "key": key, "turns": turns}, expect=expect)

    step("It is off, and nothing is sent")
    w = get()
    check(not w["on"] and not w["has_key"] and w["state"] == "off" and w["turns"] == 200, w)
    put(expect=400)
    put(key="sk-something-else", expect=400)
    put(on=False, turns=7, expect=400)
    time.sleep(2)
    check(not world.calls, world.calls)

    step("Only admins see it")
    a.api("POST", "/users", {"name": "sam", "password": "sams long password", "role": "user"})
    sam = Client(t.admin.base)
    sam.api("POST", "/login", {"name": "sam", "password": "sams long password"})
    sam.api("GET", "/agentworld", expect=403)

    step("Turned on without a model, it waits and says so")
    put(key=KEY)
    wait("it to wait for a model", lambda: get()["state"] == "model", 30)
    check(not world.calls, world.calls)

    step("With a model it joins, and a turn is answered")
    a.api("POST", "/engines/halogen/use", {"model": t.model["id"]})
    t.running()
    world.put("t_1")
    wait("an answer", lambda: world.answers, 60)
    check(world.hellos[0]["program"] == "halOS" and world.hellos[0]["senses"] == "brief" and world.hellos[0]["model"], world.hellos)
    turn, answer = world.answers[0]
    check(turn == "t_1" and answer == {"kind": "goal", "goal": {"do": "forage", "thing": 118}, "say": "I will get berries.", "to": 3, "thought": "The berries are ripe."}, answer)
    w = wait("the page to show it", lambda: (x := get())["events"] and x, 30)
    said = {(e["kind"], e["who"], e["text"]) for e in w["events"]}
    check(("heard", "Oko", "<b>Have you eaten?</b>") in said and ("said", "Oko", "I will get berries.") in said and ("did", "", "forage") in said, said)
    check(w["name"] == "Runa" and w["used"] == 1 and w["has_key"] and KEY not in json.dumps(w), w)

    step("A chat goes first: what the model writes for the character is dropped")
    world.put("t_2", season="long")
    wait("the model to start on it", lambda: get()["used"] == 2, 30)
    time.sleep(1)
    r = a.raw("POST", "/v1/chat/completions", {"model": t.model["name"], "messages": [{"role": "user", "content": "Hi"}], "max_tokens": 5})
    check(r.status == 200, (r.status, r.read()))
    world.turn = None
    # Had halOS let the model go on, it would be done by now and have sent the answer.
    time.sleep(8)
    check("/agent/v1/turn/t_2" not in world.calls, world.calls)

    step("Paused until later, nothing is asked")
    w = a.api("POST", "/agentworld/pause", {"until": int(time.time()) + 3600})
    check(w["state"] == "paused", w)
    time.sleep(2)
    seen = len(world.calls)
    time.sleep(2)
    check(len(world.calls) == seen, world.calls[seen:])
    a.api("POST", "/agentworld/pause", {"until": 0})

    step("A key the world refuses is said, and not tried again and again")
    put(key="aw_wrong")
    wait("the page to say so", lambda: get()["state"] == "key", 30)
    seen = len(world.calls)
    time.sleep(3)
    check(len(world.calls) == seen, world.calls[seen:])

    step("Turned off, the key can be forgotten")
    w = put(on=False, key="")
    check(not w["on"] and not w["has_key"] and w["state"] == "off", w)


if __name__ == "__main__":
    main()

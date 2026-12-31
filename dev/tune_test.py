#!/usr/bin/env python3
""""Tune for me": finds the faster setting, goes back, keeps the person's settings when stopped, and
puts them back when halOS is stopped in the middle."""
import sys
import tempfile

from api_test import Failed, Run, Test, check, step, wait

SLOW = "HALOGEN_DRAFTER_DEFAULT"


def main():
    code = 1
    with tempfile.TemporaryDirectory() as d:
        run = Run(HALOS_DEV_DIR=d, FAKE_TPS="60")
        try:
            run.start()
            t = Test(run.base, run.hf, None)
            for part in (t.setup, t.download, t.use):
                part()
            a = t.admin
            config = lambda: a.api("GET", "/engines/halogen")["config"]
            tuning = lambda: a.api("GET", "/tune")

            def slow():
                a.api("PUT", "/engines/halogen/config", {**config(), "values": {SLOW: "0"}})
                t.running()

            def done():
                return wait("the tuning to end", lambda: (x := tuning())["running"] is None and x, 240, 1)

            step("Settings that make the model slow")
            slow()
            check(tuning()["can"]["engine"] == "halogen", f"nothing to tune: {tuning()}")

            step("Tune for me keeps the faster setting")
            a.api("POST", "/tune")
            a.api("POST", "/tune", expect=409)
            a.api("POST", "/speed", expect=409)
            x = done()
            f = x["found"]
            check(not x["error"] and f and f["changed"] and f["in_use"], f"it found: {x}")
            check(f["after_s"] < f["before_s"], f"not faster: {f}")
            check([r["outcome"] for r in f["rows"]] == ["start", "kept"], f"rows: {f['rows']}")
            t.running()
            check(config()["values"].get(SLOW) == "1", f"settings: {config()}")
            saves = a.api("GET", "/engines/halogen")["remembered"]["saves"]
            check([s["config"]["values"] for s in saves if s["name"] == "Before tuning"] == [{SLOW: "0"}], f"saves: {saves}")

            step("Go back to my settings")
            a.api("POST", "/tune/undo")
            t.running()
            check(config()["values"] == {SLOW: "0"} and tuning()["found"] is None, f"settings: {config()}")

            step("Stop keeps my settings")
            a.api("POST", "/tune")
            wait("the first try", lambda: (tuning()["running"] or {}).get("at") == 2, 60)
            a.api("POST", "/tune/stop")
            x = done()
            check(x["found"] and not x["found"]["changed"] and x["found"]["stopped"], f"after stopping: {x}")
            t.running()
            check(config()["values"] == {SLOW: "0"}, f"settings: {config()}")
            a.api("DELETE", "/tune")

            step("halOS is stopped in the middle of a try")
            a.api("POST", "/tune")
            wait("the first try", lambda: (tuning()["running"] or {}).get("at") == 2, 60)
            wait("the try in place", lambda: config()["values"].get(SLOW) == "1", 30)
            run.stop()
            run = Run(HALOS_DEV_DIR=d, FAKE_TPS="60")
            run.start()
            t.base = a.base = run.base
            wait("the settings to come back", lambda: config()["values"] == {SLOW: "0"}, 60)
            t.running()
            print("Every step passed.")
            code = 0
        except Failed as e:
            print(f"FAILED: {e}", file=sys.stderr)
            print("---- the last output of run.sh ----\n" + "".join(run.lines[-30:]), file=sys.stderr)
        finally:
            run.stop()
    sys.exit(code)


main()

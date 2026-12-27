#!/usr/bin/env python3
"""Copies models from pretend SMB and NFS shares (dev/bin/mount): whole ones, ones that lack a file,
changed ones, and ones made to do harm. Needs no engine, so it can run beside the other tests."""
import json
import os
import shutil
import sys
import tempfile

import fake_hf
from api_test import PASSWORD, Client, Failed, Run, check, step, wait

SIGN_IN = {"user": "tester", "password": "secret"}


def write(folder, files):
    for path, f in files.items():
        to = os.path.join(folder, path)
        os.makedirs(os.path.dirname(to), exist_ok=True)
        with open(to, "wb") as o:
            for part in f.read(0, f.size):
                o.write(part)


def fill(root):
    """A NAS as people have them."""
    repos = fake_hf.build()
    dense = repos["peonist-ai/halogen-qwen3.8-27b-ht4"].files
    write(f"{root}/llm/Qwen 27B", {p: f for p, f in dense.items() if "vision" not in p})
    write(f"{root}/llm/My tune", {**dense, "qwen38-27b-ht4.hgn": fake_hf.hgn("qwen3.8-27b-ht4", 20, "tuned")})
    write(f"{root}/llm/Embedder", repos["peonist-ai/halogen-npu-qwen3-embedding-0.6b"].files)
    write(f"{root}/llm/Old embedder", {**repos["peonist-ai/halogen-npu-qwen3-embedding-0.6b"].files, "qwen3-embedding-0.6b.hnpw": fake_hf.Big("old", 12 * fake_hf.MB, b"HNPW")})
    write(f"{root}/llm/For llama.cpp", {"some.gguf": fake_hf.Text("GGUF")})
    write(f"{root}/llm/Escape-abliterated", repos["loom-examples/Escape-loom"].files)
    # As Hugging Face's own tools keep it: names that are links to the files.
    cache = f"{root}/llm/hub/models--loom-examples--Qwen3-4B-loom"
    write(f"{cache}/blobs", repos["loom-examples/Qwen3-4B-loom"].files)
    for path in repos["loom-examples/Qwen3-4B-loom"].files:
        link = os.path.join(cache, "snapshots/0a1b", path)
        os.makedirs(os.path.dirname(link), exist_ok=True)
        os.symlink(os.path.relpath(os.path.join(cache, "blobs", path), os.path.dirname(link)), link)
    # A link to a file of the machine that copies.
    write(f"{root}/llm/Links", {p: f for p, f in dense.items() if p.startswith("tokenizer/")})
    write(f"{root}/outside", {"secret.hgn": dense["qwen38-27b-ht4.hgn"]})
    os.symlink(f"{root}/outside/secret.hgn", f"{root}/llm/Links/qwen38-27b-ht4.hgn")


def test(a, models, root):
    refused = lambda says, **body: check(says in (e := a.api("PUT", "/shares", {"kind": "smb", "server": "nas", "folder": "llm", **SIGN_IN, **body}, expect=400)["error"]), f"expected {says!r}: {e}")
    step("A share that can't be opened isn't saved, and says why")
    refused("doesn't accept this name and password", password="wrong")
    refused("wants a name and a password", user="", password="")
    refused("has no shared folder nothing", folder="nothing")
    refused("doesn't answer", server="other")
    refused("write the server".capitalize(), server="nas,exec")
    check(a.api("GET", "/shares") == [], "a share that doesn't work was saved")
    step("Connect over SMB, with the address as Windows shows it")
    s = a.api("PUT", "/shares", {"kind": "smb", "server": "\\\\nas\\llm", "folder": "", **SIGN_IN})
    check(s["name"] == "llm on nas" and "secret" not in str(a.api("GET", "/shares")), f"share: {s}")
    a.api("PUT", "/shares", {**s, "password": ""})
    side = lambda share=s: a.api("GET", f"/shares/{share['id']}/models")
    look = lambda path, share=s: [m for m in side(share)["models"] if m["path"] == path]
    all_there = {m["path"] for m in side()["models"]}
    check({"Qwen 27B", "My tune", "Embedder", "Old embedder", "Escape-abliterated"} <= all_there, f"all models on the share, wherever they are: {all_there}")
    check(s["write"] is False and side()["write"] is False, "a share is read only until somebody says otherwise")
    for bad in ("..", "../outside", "Qwen 27B/../../outside"):
        a.api("POST", f"/shares/{s['id']}/copy", {"path": bad, "name": "x"}, expect=400)

    def copy(path, end="done", share=s, removed=False):
        m = look(path, share)
        check(len(m) == 1 and not m[0]["here"], f"{path} should be one model that isn't here: {m}")
        check(m[0]["refusals_removed"] == removed, f"{path} should {'' if removed else 'not '}warn: {m}")
        if removed:
            e = a.api("POST", f"/shares/{share['id']}/copy", {"path": path, "name": m[0]["name"]}, expect=428)["error"]
            check("refusals removed" in e, f"the warning has to come first: {e}")
            a.api("POST", "/models/accept", {"repo": m[0]["repo"]})
        job = a.api("POST", f"/shares/{share['id']}/copy", {"path": path, "name": m[0]["name"]})["job"]
        find = lambda: next(j for j in a.api("GET", "/overview")["jobs"] if j["id"] == job)
        j = wait("the copy", lambda: (j := find())["state"] in ("done", "failed") and j, 60)
        check(j["state"] == end and j["copy"], f"{path}: {j}")
        if end == "failed":
            a.api("DELETE", f"/jobs/{job}")
            return j["message"]
        check(j["done"] == j["total"] > 0, f"{path}: {j}")
        check(look(path, share)[0]["here"], f"{path} should be here now")
        return next(x for x in a.api("GET", "/models")["installed"] if x["id"] == j["model"])

    step("A model halOS knows: what is missing comes from Hugging Face")
    check(look("Qwen 27B")[0]["missing"] == 5 * fake_hf.MB, f"the vision file is missing: {look('Qwen 27B')}")
    m = copy("Qwen 27B")
    check(m["source"] == "huggingface" and m["repo"] == "peonist-ai/halogen-qwen3.8-27b-ht4", f"it is the known one: {m}")
    step("One with other weights is a model of its own")
    tuned = look("My tune")[0]
    check(tuned["name"] == "qwen38-27b-ht4", f"tuned: {tuned}")
    a.api("DELETE", f"/models/{m['id']}")
    m = copy("My tune")
    check(m["source"] == "local" and m["engine"] == "halogen" and m["update"] is None, f"tuned: {m}")
    a.api("POST", "/models/check")
    step("A Loom package from the folder of Hugging Face's own tools")
    m = copy("hub/models--loom-examples--Qwen3-4B-loom/snapshots/0a1b")
    check(m["format"] == "loom" and m["name"] == "Qwen3-4B-loom", f"loom: {m}")
    step("A helper for the NPU, and one of another version")
    check("isn't the version" in copy("Old embedder", "failed"), "another version can't run")
    check(copy("Embedder")["kind"] == "npu", "it should be a helper")
    step("Files made to do harm")
    check(look("Links") == [], "a link out of the share must not count")
    e = copy("Escape-abliterated", "failed", removed=True)
    check("trust" in e, f"a package that writes elsewhere: {e}")
    check(not os.path.exists(os.path.join(models, "..", "escaped")), "it wrote outside its folder")
    check(os.listdir(os.path.join(models, ".new")) == [], "what didn't work should be gone")
    both_ways(a, models, root, s, side, look, copy)
    usb_drives(a, models, os.path.join(os.path.dirname(os.path.dirname(root)), "usb"), installed)
    step("Save the settings there by themselves")
    nas = os.path.join(root, "llm/Backups")
    plan = {"share": s["id"], "folder": "Backups", "weekly": False, "keep": 2, "password": "a backup password"}
    e = a.api("PUT", "/backup/auto", plan, expect=400)["error"]
    check("folder exists" in e and a.api("GET", "/backup/auto") == {"share": ""}, f"without the folder: {e}")
    os.mkdir(nas)
    a.api("PUT", "/backup/auto", {**plan, "password": "short"}, expect=400)
    b = a.api("PUT", "/backup/auto", plan)
    check(b["last"] and not b["error"] and "password" not in b, f"plan: {b}")
    (first,) = os.listdir(nas)
    text = open(f"{nas}/{first}").read()
    check("tester" not in text and a.api("POST", "/backup/restore", {"password": plan["password"], "file": json.loads(text)})["missing"] is not None, "the file has to open")
    a.api("PUT", "/backup/auto", {**plan, "password": ""})
    start = first[: -len("2026-12-31.json")]
    for name in (start + "2020-01-01.json", start + "2020-01-02.json", "holiday.json"):
        open(f"{nas}/{name}", "w").close()
    a.api("POST", "/backup/auto/run", {})
    check(sorted(os.listdir(nas)) == sorted([first, start + "2020-01-02.json", "holiday.json"]), f"two of ours and the other file stay: {os.listdir(nas)}")
    check("backups go there" in a.api("DELETE", f"/shares/{s['id']}", expect=409)["error"], "a share in use can't go")
    os.rename(nas, nas + " gone")
    a.api("POST", "/backup/auto/run", {}, expect=400)
    check(any(x["id"].startswith("backup-") for x in a.api("GET", "/overview")["alerts"]), "a failed backup must show")
    a.api("DELETE", "/backup/auto")
    check(not any(x["id"].startswith("backup-") for x in a.api("GET", "/overview")["alerts"]), "it is off")
    step("The same over NFS, then remove both shares")
    n = a.api("PUT", "/shares", {"kind": "nfs", "server": "nas:/llm", "folder": "", "user": "", "password": ""})
    check(look("Embedder", n), "the models over NFS")
    for x in (s, n):
        a.api("DELETE", f"/shares/{x['id']}")
    check(a.api("GET", "/shares") == [], "both should be gone")
    a.api("GET", f"/shares/{n['id']}/models", expect=(400, 404))


def installed(a, **having):
    return [m for m in a.api("GET", "/models")["installed"] if all(m[k] == v for k, v in having.items())]


def finish(a, job, end="done"):
    find = lambda: next(j for j in a.api("GET", "/overview")["jobs"] if j["id"] == job)
    j = wait("the job", lambda: (j := find())["state"] in ("done", "failed") and j, 90)
    check(j["state"] == end, f"{j}")
    return j


def both_ways(a, models, root, s, side, look, copy):
    top = os.path.join(root, "llm/halos-models")
    send = f"/shares/{s['id']}/send"
    step("Nothing goes to a share that is read only")
    repo = "loom-examples/Qwen3-4B-loom"
    for old in installed(a, name="Qwen3-4B-loom"):
        a.api("DELETE", f"/models/{old['id']}")
    finish(a, a.api("POST", "/models/download", {"source": "huggingface", "repo": repo})["job"])
    (m,) = installed(a, repo=repo)
    check("read only" in a.api("POST", send, {"model": m["id"]}, expect=403)["error"], "read only")
    check("read only" in a.api("POST", send + "/check", {"models": [m["id"]]}, expect=400)["error"], "read only")
    check(not os.path.exists(top), "it wrote to a share that is read only")

    step("Allow it, and copy a model there")
    check(a.api("PUT", "/shares", {**s, "password": "", "write": True})["write"], "not allowed now")
    # The blobs of Hugging Face's own folders are the same model, so it counts as there.
    check(m["id"] in side()["present"], f"the same files are on the share already: {side()['present']}")
    os.rename(os.path.join(root, "llm/hub"), os.path.join(root, "hidden-hub"))
    check(m["id"] not in side()["present"], f"not there: {side()['present']}")
    r = a.api("POST", send + "/check", {"models": [m["id"]]})
    check(r["size"] > 0 and r["free"] > r["size"], f"check: {r}")
    check(not os.path.exists(top) and not [f for f in os.listdir(os.path.join(root, "llm")) if f.startswith(".halos")], "checking left something")
    j = finish(a, a.api("POST", send, {"model": m["id"]})["job"])
    check(j["sends"] == m["id"] and j["done"] == j["total"] > 0, f"{j}")
    check(os.listdir(top) == [m["id"]], f"one folder, under its name: {os.listdir(top)}")
    note = json.load(open(f"{top}/{m['id']}/halos-model.json"))
    check(note["repo"] == repo and note["name"] == m["name"], f"note: {note}")
    check(m["id"] in side()["present"], "it should be on the share now")
    check("already" in a.api("POST", send + "/check", {"models": [m["id"]]}, expect=409)["error"], "not twice")
    check(os.path.isdir(os.path.join(models, m["id"])), "it has to stay here too")

    step("It comes back as what it was")
    a.api("DELETE", f"/models/{m['id']}")
    back = copy(f"halos-models/{m['id']}")
    check((back["source"], back["repo"], back["name"], back["id"]) == ("huggingface", repo, m["name"], m["id"]), f"back: {back}")

    step("A changed file on the share doesn't pass as the original")
    a.api("DELETE", f"/models/{back['id']}")
    weights = next(f["path"] for f in note["files"] if f["path"].endswith(".gguf"))
    with open(f"{top}/{m['id']}/{weights}", "r+b") as f:
        f.seek(100)
        f.write(b"changed")
    changed = copy(f"halos-models/{m['id']}")
    check(changed["source"] == "local" and changed["repo"].startswith("_share/"), f"changed: {changed}")
    a.api("DELETE", f"/models/{changed['id']}")

    step("A model damaged here isn't copied, and leaves nothing behind")
    finish(a, a.api("POST", "/models/download", {"source": "huggingface", "repo": repo})["job"])
    (m,) = installed(a, repo=repo)
    with open(os.path.join(models, m["id"], weights), "r+b") as f:
        f.seek(100)
        f.write(b"damaged")
    j = finish(a, a.api("POST", send, {"model": m["id"]})["job"], "failed")
    check("damaged on this machine" in j["message"], f"{j}")
    check(not look(f".{m['id']}.part"), "half a copy showed as a model")
    a.api("DELETE", f"/jobs/{j['id']}")
    check(sorted(os.listdir(top)) == [m["id"]], f"the half copy should be gone: {os.listdir(top)}")

    step("A link in a model's folder never leads a file of this machine to the share")
    os.remove(os.path.join(models, m["id"], weights))
    os.symlink("/etc/hostname", os.path.join(models, m["id"], weights))
    j = finish(a, a.api("POST", send, {"model": m["id"]})["job"], "failed")
    check(not os.path.exists(os.path.join(top, f".{m['id']}.part", weights)), f"it followed the link: {j}")
    a.api("DELETE", f"/jobs/{j['id']}")
    check(len(os.listdir(top)) == 1, f"the half copy should be gone: {os.listdir(top)}")
    a.api("DELETE", f"/models/{m['id']}")
    os.rename(os.path.join(root, "hidden-hub"), os.path.join(root, "llm/hub"))


def usb_drives(a, models, usb, installed):
    step("A USB drive shows up when it is plugged in, and models go there and back")
    check(a.api("GET", "/usb") == [], "no drive yet")
    stick = os.path.join(usb, "exfat_STICK")
    os.makedirs(stick)
    os.makedirs(os.path.join(usb, "apfs_MAC"))
    mac, d = a.api("GET", "/usb")
    check("never formats" in mac["problem"] and d["problem"] == "" and d["name"] == "STICK" and d["format"] == "exFAT", f"{mac} {d}")
    a.api("GET", f"/shares/{mac['id']}/models", expect=404)
    repo = "loom-examples/Qwen3-4B-loom"
    finish(a, a.api("POST", "/models/download", {"source": "huggingface", "repo": repo})["job"])
    (m,) = installed(a, repo=repo)
    side = lambda: a.api("GET", f"/shares/{d['id']}/models")
    empty = side()  # asked once: the free space it carries changes as the machine writes
    check((empty["write"], empty["models"], empty["present"]) == (True, [], []), f"empty: {empty}")
    a.api("POST", f"/shares/{d['id']}/send/check", {"models": [m["id"]]})
    finish(a, a.api("POST", f"/shares/{d['id']}/send", {"model": m["id"]})["job"])
    there = side()
    check(there["present"] == [m["id"]] and [x["path"] for x in there["models"]] == [f"halos-models/{m['id']}"], f"{there}")
    a.api("DELETE", f"/models/{m['id']}")
    finish(a, a.api("POST", f"/shares/{d['id']}/copy", {"path": there["models"][0]["path"], "name": there["models"][0]["name"]})["job"])
    check(installed(a, repo=repo), "it should be back, under its own name")

    step("A FAT32 stick takes no file over 4 GB")
    os.makedirs(os.path.join(usb, "vfat_SMALL"))
    small = next(x for x in a.api("GET", "/usb") if x["name"] == "SMALL")
    (m,) = installed(a, repo=repo)
    big = os.path.join(models, m["id"], "parameter/Qwen3-4B-Q4_K_M.gguf")
    size = os.path.getsize(big)
    os.truncate(big, 5 << 30)
    e = a.api("POST", f"/shares/{small['id']}/send/check", {"models": [m["id"]]}, expect=400)["error"]
    check("FAT32" in e and "exFAT" in e, e)
    os.truncate(big, size)

    step("Safely remove, then pull it out")
    a.api("POST", f"/usb/{d['id']}/eject", {})
    check(next(x for x in a.api("GET", "/usb") if x["id"] == d["id"])["ejected"], "not removed")
    a.api("GET", f"/shares/{d['id']}/models", expect=404)
    a.api("POST", f"/usb/{d['id']}/open", {})
    side()
    a.api("POST", f"/usb/{d['id']}/eject", {})
    a.api("POST", f"/usb/{small['id']}/eject", {})
    os.rename(stick, stick + ".out")
    stick_gone = [x["name"] for x in a.api("GET", "/usb")]
    check("STICK" not in stick_gone, f"{stick_gone}")
    a.api("GET", f"/shares/{d['id']}/models", expect=404)
    check("USB" in a.api("PUT", "/shares", {"kind": "usb", "server": "x", "folder": "y", "user": "", "password": ""}, expect=400)["error"], "a drive can't be saved as a share")
    for f in os.listdir(usb):
        shutil.rmtree(os.path.join(usb, f))
    (m,) = installed(a, repo=repo)
    a.api("DELETE", f"/models/{m['id']}")


def main():
    code, run = 1, None
    with tempfile.TemporaryDirectory() as d:
        try:
            fill(os.path.join(d, "shares/nas"))
            run = Run(HALOS_DEV_DIR=os.path.join(d, "halos"), FAKE_SHARES=os.path.join(d, "shares"), FAKE_USB=os.path.join(d, "usb"), FAKE_HF_RATE="0")
            run.start()
            a = Client(run.base)
            a.api("POST", "/setup", {"password": PASSWORD})
            test(a, os.path.join(d, "halos/models"), os.path.join(d, "shares/nas"))
            left = [f for f in os.listdir(os.path.join(d, "halos/mounted"))]
            check(left == [], f"still connected, or a password was left: {left}")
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

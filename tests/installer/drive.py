#!/usr/bin/env python3
"""Adds a drive for models with plan, with pretend disk tools: the disk halOS is on is never
offered, and nothing is erased unless the answers agree to it.
"""
import json, os, pathlib, subprocess, tempfile

plan = pathlib.Path(__file__).resolve().parents[2] / "installer/plan"
tmp = pathlib.Path(tempfile.mkdtemp())
# Named after devices that exist everywhere, because the installer locks the disk.
disks = json.dumps({"blockdevices": [
    {"name": n, "type": "disk", "tran": "nvme", "rm": False, "ro": False, "size": 2000000000000, "model": m}
    for n, m in (("full", "System"), ("zero", "Second"))]})
fakes = {name: f'echo "{name} $*" >> "$D/said"' for name in ("sfdisk", "wipefs", "mkfs.xfs", "udevadm")}
fakes |= {name: "" for name in ("blkid", "findmnt", "lspci")}
fakes["lsblk"] = f"""case "$*" in
  *-J*) echo '{disks}' ;;
  *MOUNTPOINTS*/dev/full) echo /sysroot ;;
  *PARTN,PATH*) echo '1 /dev/made' ;;
esac"""
for name, script in fakes.items():
    (tmp / name).write_text(f"#!/bin/sh\n{script}\n")
    (tmp / name).chmod(0o755)


def run(what, answers=None):
    d = pathlib.Path(tempfile.mkdtemp())
    env = {**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}", "D": str(d)}
    if answers is not None:
        (d / "answers").write_text(answers)
        env["HALOS_ANSWERS"] = str(d / "answers")
    r = subprocess.run([plan, what, d / "out"], capture_output=True, text=True, stdin=subprocess.DEVNULL, env=env)
    did = (d / "said").read_text() if (d / "said").exists() else ""
    return r.returncode, r.stdout, did, (d / "out").read_text() if (d / "out").exists() else ""


code, said, did, out = run("spare")
assert code == 0 and [d["name"] for d in json.loads(out)] == ["zero"], said + out

good = "disk=zero\nerase=yes\nid=0a1b2c3d\n"
for bad in (good.replace("erase=yes", "erase=no"), good.replace("zero", "full"), good.replace("0a1b2c3d", "x")):
    code, said, did, _ = run("extra", bad)
    assert code == 1 and "Nothing on any disk was changed" in said, said
    assert "sfdisk" not in did and "mkfs" not in did and "wipefs" not in did, did

code, said, did, out = run("extra", good)
assert code == 0 and out == "zero\n", said
assert "sfdisk" in did and "/dev/zero" in did and "mkfs.xfs -q -f -L halos-extra /dev/made" in did, did
assert "/dev/full" not in did, did
print("A drive for models is made only from one that is free, and only when that is agreed to.")

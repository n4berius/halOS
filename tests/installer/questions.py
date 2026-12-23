#!/usr/bin/env python3
"""Answers the installer's questions on a pretend display, with a pretend disk.

The display gets only standard output, as on a machine: a question that goes to standard error
isn't seen there, and this fails.
"""
import os, pathlib, pty, select, subprocess, sys, tempfile, time

plan = pathlib.Path(__file__).resolve().parents[2] / "installer/plan"
tmp = pathlib.Path(tempfile.mkdtemp())
disk = '{"blockdevices":[{"name":"vda","type":"disk","tran":"nvme","rm":false,"ro":false,"size":200000000000,"model":"Test"}]}'
fakes = {name: "" for name in ("blkid", "findmnt", "wipefs", "sfdisk", "udevadm", "lspci")}
fakes["lsblk"] = f"case \"$*\" in *-J*) echo '{disk}' ;; '-dnro NAME') echo vda ;; esac"
for name, script in fakes.items():
    (tmp / name).write_text(f"#!/bin/sh\n{script}\n")
    (tmp / name).chmod(0o755)

screen, keyboard = pty.openpty()
installer = subprocess.Popen(
    [plan, tmp / "plan"], stdin=keyboard, stdout=keyboard, stderr=subprocess.DEVNULL, start_new_session=True,
    env={**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}", "HALOS_LIVE": "install"})
os.close(keyboard)
shown = b""


def see(text):
    global shown
    end = time.time() + 10
    while text.encode() not in shown:
        if time.time() > end:
            sys.exit(f"the display never showed {text!r}, but:\n{shown.decode()}")
        if select.select([screen], [], [], 0.2)[0]:
            shown += os.read(screen, 4096)
    shown = shown.split(text.encode(), 1)[1]


def answer(question, reply):
    see(question)
    time.sleep(0.1)
    os.write(screen, reply.encode() + b"\n")


answer("q to stop:", "1")
answer("Password:", "short")
see("at least 8")
answer("Password:", "long enough")
answer("again:", "but different")
see("didn't match")
answer("Password:", "long enough")
answer("again:", "long enough")
assert b"long" not in shown
answer("Type erase to go on:", "erase")
assert installer.wait(10) == 0
disk, keep, password, _ = (tmp / "plan").read_text().splitlines()
assert (disk, keep) == ("vda", "no")
salt = password.split("$")[2]
assert password == subprocess.run(["openssl", "passwd", "-6", "-salt", salt, "long enough"],
                                  capture_output=True, text=True, check=True).stdout.strip()
print("The installer shows every question.")

#!/usr/bin/env python3
"""Answers the installer's questions on a pretend display, with a pretend disk.

The display gets only standard output, as on a machine: a question that goes to standard error
isn't seen there, and this fails. The pretend machine is a Strix Halo with 128 GB whose firmware keeps
96 GB for graphics, so the kernel's memory limits are checked too.
"""
import os, pathlib, pty, select, subprocess, sys, tempfile, time

plan = pathlib.Path(__file__).resolve().parents[2] / "installer/plan"
tmp = pathlib.Path(tempfile.mkdtemp())
# Named after a device that exists everywhere, because the installer locks the disk.
disk = '{"blockdevices":[{"name":"zero","type":"disk","tran":"nvme","rm":false,"ro":false,"size":200000000000,"model":"Test"}]}'
fakes = {name: "" for name in ("blkid", "findmnt", "wipefs", "sfdisk", "udevadm", "lspci")}
fakes["lsblk"] = f"case \"$*\" in *-J*) echo '{disk}' ;; '-dnro NAME') echo zero ;; esac"
fakes["lspci"] = "echo c6:00.0 0300: 1002:1586"
gpu = tmp / "sys/bus/pci/devices/0000:c6:00.0"
gpu.mkdir(parents=True)
(gpu / "vendor").write_text("0x1002\n")
(gpu / "device").write_text("0x1586\n")
(gpu / "mem_info_vram_total").write_text(f"{96 << 30}\n")
(tmp / "meminfo").write_text("MemTotal:       32500000 kB\n")
for name, script in fakes.items():
    (tmp / name).write_text(f"#!/bin/sh\n{script}\n")
    (tmp / name).chmod(0o755)

screen, keyboard = pty.openpty()
installer = subprocess.Popen(
    [plan, "install", tmp / "plan"], stdin=keyboard, stdout=keyboard, stderr=subprocess.DEVNULL, start_new_session=True,
    env={**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}",
         "HALOS_SYS": str(tmp / "sys"), "HALOS_MEMINFO": str(tmp / "meminfo")})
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
answer("Type erase to go on:", "erase")
assert installer.wait(10) == 0
disk, keep, kargs = (tmp / "plan").read_text().splitlines()
assert (disk, keep) == ("zero", "no")
# 124 of 128 GiB, although the system sees only 31 of them.
assert kargs == "iommu=pt amdgpu.gttsize=126976 ttm.pages_limit=32505856", kargs
print("The installer shows every question.")

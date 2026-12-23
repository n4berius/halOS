"""Picks the boot menu's unattended entry (the second) through the QEMU monitor.

Usage: grub-pick.py <monitor socket> <serial log>
GRUB draws its menu on the serial port too, so the log shows when to press the keys.
"""
import pathlib, socket, sys, time

monitor, serial = sys.argv[1], pathlib.Path(sys.argv[2])


def wait(what, seconds, ready):
    end = time.time() + seconds
    while not ready():
        if time.time() > end:
            sys.exit(f"{what} never came")
        time.sleep(0.1)


def logged(text):
    return serial.exists() and text in serial.read_text(errors="replace")


mon = socket.socket(socket.AF_UNIX)
wait("the QEMU monitor", 30, lambda: mon.connect_ex(monitor) == 0)
wait("the boot menu", 120, lambda: logged("executed automatically"))
for key in ("down", "ret"):
    mon.send(f"sendkey {key}\n".encode())
    time.sleep(0.2)
# Only the unattended entry writes the installer's messages to the serial port.
wait("the unattended install", 240, lambda: logged("Installing on "))

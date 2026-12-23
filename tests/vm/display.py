"""Installs halOS as a person at the machine would: reads the display and types on the keyboard.

Usage: PASSWORD=... display.py <QEMU monitor socket>
"""
import os, socket, subprocess, sys, time

password = os.environ["PASSWORD"]
monitor = socket.socket(socket.AF_UNIX)
monitor.connect(sys.argv[1])
ssh = ["sshpass", "-p", password, "ssh", "-o", "StrictHostKeyChecking=no", "-o", "UserKnownHostsFile=/dev/null",
       "-o", "LogLevel=ERROR", "-o", "PubkeyAuthentication=no", "-p", "2222", "halos_admin@127.0.0.1"]


def screen():
    # The text on the first console, without line ends.
    r = subprocess.run([*ssh, "sudo -S -p '' cat /dev/vcs1"], input=password + "\n", capture_output=True, text=True)
    return r.stdout


def see(text, seconds=30):
    end = time.time() + seconds
    while text not in (now := screen()):
        if time.time() > end:
            shown = "\n".join(line for i in range(0, len(now), 80) if (line := now[i:i + 80].strip()))
            sys.exit(f"FAIL  the display never showed {text!r}, but:\n{shown}")
        time.sleep(1)


def answer(question, reply, seconds=30):
    see(question, seconds)
    for key in [{" ": "spc"}.get(c, c) for c in reply] + ["ret"]:
        monitor.send(f"sendkey {key}\n".encode())
        time.sleep(0.15)


answer("How do you want to set it up?", "1")
see("http://10.0.2.15")
print("ok    the display says how to reach it in a browser")
answer("Press Enter to go back.", "")
answer("How do you want to set it up?", "2")
answer("q to stop:", "1")
answer("Password:", password)
answer("The same password again:", "but different")
see("didn't match")
answer("Start again.  ", password)
time.sleep(1)
# The question is on the display twice by now.
answer("again: ", password)
answer("Type erase to go on:", "erase")
print("ok    the display shows every question")
answer("Restart now?", "no", 900)
print("ok    halOS installs without internet")

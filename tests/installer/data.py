#!/usr/bin/env python3
"""Runs the installer's last step, setup-data, with pretend disk tools.

It tries what can't be seen in a virtual machine with a working TPM: an encrypted area that stopped
half way is cleared again, settings that nothing could open are not kept, and a recovery key that the
display showed is wiped off it.
"""
import os, pathlib, subprocess, tempfile

script = pathlib.Path(__file__).resolve().parents[2] / "installer/setup-data"
tmp = pathlib.Path(tempfile.mkdtemp())
# The pretend disk is a folder: "luks" is there while the partition is encrypted, "tpm" while
# this machine's TPM opens it, "recovery" while it has a recovery key. "fail-<step>" breaks a step.
fakes = {
    "cryptsetup": """echo "cryptsetup $*" >> "$D/said"
case "$1 $2" in
  isLuks*) [ -e "$D/luks" ] ;;
  "open --test-passphrase") [ -e "$D/tpm" ] ;;
  luksFormat*) [ ! -e "$D/fail-format" ] && touch "$D/luks" ;;
  open*) [ ! -e "$D/fail-open" ] ;;
esac""",
    "systemd-cryptenroll": """echo "systemd-cryptenroll $*" >> "$D/said"
if [ $# -eq 1 ]; then
  echo "SLOT TYPE"; [ ! -e "$D/tpm" ] || echo "   0 tpm2"; [ ! -e "$D/recovery" ] || echo "   1 recovery"
  exit 0
fi
case "$*" in *--recovery-key*) echo the-recovery-key ;; esac
[ ! -e "$D/fail-enrol" ]""",
    "mkfs.xfs": 'echo "mkfs.xfs $*" >> "$D/said"; case "$*" in *mapper*) [ ! -e "$D/fail-mkfs" ] ;; esac',
    "wipefs": 'echo "wipefs $*" >> "$D/said"; rm -f "$D/luks"',
    "blkid": '[ ! -e "$D/models" ] || echo xfs',
    "mktemp": 'exec /usr/bin/mktemp "$D/key.XXXXXX"',
    "chvt": "",
}
for name, text in fakes.items():
    (tmp / name).write_text(f"#!/bin/bash\n{text}\n")
    (tmp / name).chmod(0o755)


def run(*args, **disk):
    """Returns the exit code, what it said, and what it did to the disk."""
    d = pathlib.Path(tempfile.mkdtemp())
    for name, there in disk.items():
        if there:
            (d / name.replace("_", "-")).touch()
    r = subprocess.run([script, *args], capture_output=True, text=True, stdin=subprocess.DEVNULL,
                       env={**os.environ, "PATH": f"{tmp}:{os.environ['PATH']}", "D": str(d)})
    did = (d / "said").read_text() if (d / "said").exists() else ""
    assert not list(d.glob("key.*")), "the install's own key is still there"
    return r.returncode, r.stdout, did, (d / "luks").exists()


# Settings are kept when this machine's TPM opens them, or a person can with a recovery key.
for can in ({"tpm": True}, {"recovery": True}):
    code, said, did, luks = run("/dev/secure", "/dev/models", "yes", luks=True, models=True, **can)
    assert code == 0 and "are kept" in said and luks, said
    assert "luksFormat" not in did and "mkfs" not in did and "wipefs" not in did, did
    assert run("check", "/dev/secure", luks=True, **can)[0] == 0
# Ones that nothing can open stop the install, and stay as they are.
code, said, did, luks = run("check", "/dev/secure", luks=True)
assert code == 1 and "can't be kept" in said and "not changed" in said and luks, said
assert all(line.startswith(("cryptsetup isLuks", "cryptsetup open --test-passphrase", "systemd-cryptenroll /dev")) for line in did.splitlines()), did
code, said, did, luks = run("/dev/secure", "/dev/models", "yes", luks=True, models=True)
assert code == 1 and "can't be kept" in said and luks and "luksFormat" not in did and "mkfs" not in did, said + did
# A disk without settings has nothing to keep: they are made.
assert run("check", "/dev/secure")[0] == 0

# Whatever stops the making of the encrypted area, nothing half made stays.
for broken in ("fail_format", "fail_open", "fail_mkfs", "fail_enrol"):
    for keep in ("no", "yes"):
        code, said, did, luks = run("/dev/secure", "/dev/models", keep, **{broken: True})
        assert code == 1 and not luks, f"{broken}: {said}"
        assert "cleared again" in said and "cryptsetup erase -q /dev/secure" in did and "wipefs -aq /dev/secure" in did, f"{broken}: {said}{did}"
        assert "is ready" not in said
        # The next try, which keeps what is on the disk, finds nothing to keep and starts new.
        assert run("check", "/dev/secure", luks=luks)[0] == 0
# Without a TPM the display shows the recovery key, and nothing of it stays there.
console = tmp / "console"
os.environ.update(HALOS_TPM_DEVICE=str(tmp / "no-tpm"), HALOS_KEY_CONSOLE=str(console))
code, said, did, luks = run("/dev/secure", "/dev/models", "no")
assert code == 0 and "display" in said and "the-recovery-key" not in said, said
left = console.read_bytes()
assert left == b"\x1b[3J\x1bc", left
print("The installer keeps only settings that can be opened, and leaves nothing half made.")

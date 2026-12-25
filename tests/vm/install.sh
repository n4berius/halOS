#!/bin/bash
# Installs halOS from its USB image in a virtual machine with Secure Boot, a TPM and no internet:
# by answering the questions on its display, on a disk that an old system keeps busy, then from the web UI. Sets it up on the first visit,
# restarts it, then reinstalls it from the web UI, keeping the data. Usage: tests/vm/install.sh <USB image> <new folder for the logs>
set -euo pipefail
usb="$(realpath "$1")"; mkdir "$2"; out="$(realpath "$2")"
here="$(cd "$(dirname "$0")" && pwd)"
password='vm test password'
mkdir "$out/tpm"
cp /usr/share/OVMF/OVMF_VARS_4M.ms.fd "$out/vars.fd"
qemu-img create -q -f qcow2 "$out/disk.qcow2" 200G
# A second drive, which the installed system takes for more models.
qemu-img create -q -f qcow2 "$out/second.qcow2" 200G
python3 "$here/engine.py" "$out/whoami.json"

vm() { # name of the serial log, more arguments...
  local log="$1"; shift
  swtpm socket --tpm2 --daemon --terminate --tpmstate "dir=$out/tpm" --ctrl "type=unixio,path=$out/tpm/sock"
  qemu-system-x86_64 -enable-kvm -cpu host -m 8G -smp 4 -machine q35,smm=on \
    -global driver=cfi.pflash01,property=secure,value=on \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd \
    -drive "if=pflash,format=raw,unit=1,file=$out/vars.fd" \
    -drive "file=$out/disk.qcow2,if=virtio,discard=unmap" \
    -drive "file=$out/second.qcow2,if=virtio,discard=unmap" \
    -chardev "socket,id=tpm,path=$out/tpm/sock" -tpmdev emulator,id=tpm0,chardev=tpm -device tpm-tis,tpmdev=tpm0 \
    -nic "user,model=virtio-net-pci,restrict=${offline:-off},hostfwd=tcp:127.0.0.1:2222-:22,hostfwd=tcp:127.0.0.1:18080-:80,hostfwd=tcp:127.0.0.1:18081-:8080" \
    -vga virtio -display none -monitor "unix:$out/$log.monitor,server,nowait" -serial "file:$out/$log.log" "$@" &
  qemu=$!
}
trap 'kill "${qemu:-}" 2> /dev/null || true' EXIT
shot() { # name of the serial log
  python3 -c 'import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.send(f"screendump {sys.argv[2]} -f png\n".encode()); time.sleep(2)' \
    "$out/$1.monitor" "$out/$1.png" || true
}
wait_off() { # seconds, name of the serial log
  timeout "$1" tail --pid="$qemu" -f /dev/null && return
  shot "$2"; tail -n 80 "$out/$2.log"
  echo "the machine didn't turn off" >&2
  return 1
}
opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -o PubkeyAuthentication=no)
remote() { sshpass -p "$password" ssh "${opts[@]}" -p 2222 halos_admin@127.0.0.1 "$@"; }

root() { remote "echo '$password' | sudo -S -p '' $*"; }
signed_in() { # name of the serial log
  for _ in $(seq 60); do
    if remote true 2> /dev/null; then return; fi
    sleep 5
  done
  shot "$1"; tail -n 60 "$out/$1.log"
  echo "halos_admin couldn't sign in" >&2
  return 1
}
from_usb() { # name of the serial log, more arguments...
  local log="$1"; shift
  echo "=== $log"
  offline=on vm "$log" -drive "file=$usb,format=raw,if=none,id=usb,readonly=on" -device qemu-xhci \
    -device usb-storage,drive=usb,bootindex=0 "$@"
}
# Reading the display needs a sign-in. The machine's firmware, which QEMU plays, sets a password.
with_password() {
  from_usb "$1" -smbios "type=11,value=io.systemd.credential:halos.admin-password=$password"
  signed_in "$1"
}
send() { sshpass -p "$password" scp -q "${opts[@]}" -P 2222 "$@" halos_admin@127.0.0.1:/tmp/; }
# What another system leaves on a disk, which the next start then switches on by itself.
old_system() {
  with_password "$1"
  send "$here/old-system.sh"
  root bash /tmp/old-system.sh make
  root systemctl poweroff || true
  wait_off 180 "$1"
}
on_display() {
  with_password "$1"
  send "$here/old-system.sh"
  root bash /tmp/old-system.sh use
  PASSWORD="$password" python3 "$here/display.py" "$out/$1.monitor" || { shot "$1"; exit 1; }
  root systemctl poweroff || true
  wait_off 180 "$1"
}
web() { # path, JSON to send, method
  curl -sf -m 20 -b "$out/cookies" -c "$out/cookies" -H 'Content-Type: application/json' -H 'x-halos: 1' \
    "http://127.0.0.1:18080/api/$1" ${2:+-d "$2"} ${3:+-X "$3"}
}
answers() { # name of the serial log
  for _ in $(seq 60); do
    if web session > /dev/null 2>&1; then return; fi
    sleep 5
  done
  echo "FAIL  the web UI never answered" >&2; shot "$1"; exit 1
}
refused() { # why nobody can sign in with SSH yet
  if remote true 2> /dev/null; then echo "FAIL  SSH lets halos_admin in $1" >&2; exit 1; fi
  echo "ok    SSH refuses halos_admin $1"
}
# As a person would who has only a browser: nobody gave this machine a password.
in_browser() { # name of the serial log, keep, erase
  from_usb "$1" -smbios "type=11,value=io.systemd.credential:halos.erase-code=4821"
  rm -f "$out/cookies"
  answers "$1"
  web session | jq -e '.state == "ready"' > /dev/null || { echo "FAIL  trying halOS asks for a password: $(web session)" >&2; exit 1; }
  echo "ok    trying halOS asks for no password"
  refused "without a password"
  if web live/begin "{\"what\": \"install\", \"disk\": \"vda\", \"keep\": $2, \"erase\": $3, \"code\": \"0000\"}" > /dev/null 2>&1; then
    echo "FAIL  a wrong code installs halOS" >&2; exit 1
  fi
  if web ssh '{"on": true}' PUT > /dev/null 2>&1; then echo "FAIL  the web turns SSH on before halOS is installed" >&2; exit 1; fi
  web live/begin "{\"what\": \"install\", \"disk\": \"vda\", \"keep\": $2, \"erase\": $3, \"code\": \"4821\"}" > /dev/null
  local said state=running
  for _ in $(seq 120); do
    said="$(web live || true)"; state="$(jq -r .job.state <<< "$said" || true)"
    case "$state" in done | failed) break ;; esac
    sleep 5
  done
  [ "$state" = "done" ] || { echo "FAIL  the install from the web UI: $said" >&2; shot "$1"; exit 1; }
  echo "ok    the web UI installs"
  python3 -c 'import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.send(b"system_powerdown\n"); time.sleep(1)' "$out/$1.monitor"
  wait_off 180 "$1"
}
first_visit() { # name of the serial log
  echo "=== $1"
  vm "$1"
  rm -f "$out/cookies"
  answers "$1"
  web session | jq -e '.state == "setup"' > /dev/null || { echo "FAIL  the first visit doesn't ask for a password: $(web session)" >&2; exit 1; }
  refused "before the first visit"
  web setup "{\"password\": \"$password\"}" > /dev/null
  if web setup '{"password": "another password"}' > /dev/null 2>&1; then echo "FAIL  a second visitor can set the password" >&2; exit 1; fi
  refused "while SSH is off"
  web ssh '{"on": true}' PUT > /dev/null
  signed_in "$1"
  echo "ok    the first visit sets the password, once, and the web turns SSH on"
  root systemctl poweroff || true
  wait_off 180 "$1"
}
# A reinstall keeps the password, but starts with SSH off as every new system does.
ssh_again() { # name of the serial log
  echo "=== $1"
  vm "$1"
  rm -f "$out/cookies"
  answers "$1"
  web login "{\"name\": \"halos_admin\", \"password\": \"$password\"}" > /dev/null
  refused "after the reinstall"
  web ssh '{"on": true}' PUT > /dev/null
  signed_in "$1"
  root systemctl poweroff || true
  wait_off 180 "$1"
}
check() { # stage
  echo "=== $1"
  # Two more network cards, each on a network of its own, to combine. With a speed, as real ones
  # have: without one, Linux can't group them for LACP.
  vm "$1" -netdev user,id=second,net=10.0.3.0/24,restrict=on \
    -device virtio-net-pci,netdev=second,speed=10000,duplex=full \
    -netdev user,id=third,net=10.0.4.0/24,restrict=on \
    -device virtio-net-pci,netdev=third,speed=10000,duplex=full
  signed_in "$1"
  shot "$1"
  send "$here/check.sh" "$out/whoami.json" \
    || { echo "halos_admin couldn't sign in" >&2; tail -n 60 "$out/$1.log"; exit 1; }
  root bash /tmp/check.sh "$1"
  # GRUB draws its menu on the serial port too.
  sed 's/\x1b\[[0-9;?]*[A-Za-z]//g' "$out/$1.log" | grep -a 'halOS [0-9.]* (ostree:0)' > /dev/null \
    || { echo "FAIL  the start menu doesn't show halOS" >&2; head -c 6000 "$out/$1.log"; exit 1; }
  echo "ok    the start menu shows halOS"
  # From outside, through the firewall.
  curl -sf -m 10 http://127.0.0.1:18080/ | grep '<title>halOS' > /dev/null \
    || { echo "FAIL  the web UI can't be reached over the network" >&2; exit 1; }
  # Only the web service may talk to the engine: it checks who asks.
  ! curl -s -m 10 http://127.0.0.1:18081/ > /dev/null \
    || { echo "FAIL  the engine can be reached over the network" >&2; exit 1; }
  echo "ok    the network reaches the web UI, and not the engine"
  root systemctl poweroff || true
  wait_off 180 "$1"
}

iommu() { # stage
  echo "=== iommu-$1"
  vm "iommu-$1"
  signed_in "iommu-$1"
  send "$here/iommu.sh"
  root bash /tmp/iommu.sh "$1"
  root systemctl poweroff || true
  wait_off 180 "iommu-$1"
}
shares() {
  echo "=== shares"
  sudo "$here/share-servers.sh" start /srv/halos-shares
  vm shares
  signed_in shares
  send "$here/shares.sh"
  root bash /tmp/shares.sh "'$password'" /srv/halos-shares/nas/llm
  root systemctl poweroff || true
  wait_off 180 shares
  sudo "$here/share-servers.sh" stop /srv/halos-shares
}
old_system old-system
on_display install-display
in_browser install false true
first_visit setup
check first
check restarted
shares
# The password isn't set again after this: it comes back with the settings.
in_browser reinstall true false
ssh_again reinstalled-ssh
check reinstalled
if grep -q AuthenticAMD /proc/cpuinfo; then iommu change; iommu off; iommu on
else echo "skip  turning the IOMMU off: this machine has no AMD processor"; fi
echo "All of it works."

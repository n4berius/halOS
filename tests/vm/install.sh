#!/bin/bash
# Installs halOS from its USB image in a virtual machine with Secure Boot and a TPM, restarts it,
# then reinstalls it keeping the data. Usage: tests/vm/install.sh <iso> <new folder for the logs>
set -euo pipefail
iso="$(realpath "$1")"; mkdir "$2"; out="$(realpath "$2")"
here="$(cd "$(dirname "$0")" && pwd)"
password='vm test password'
mkdir "$out/tpm" "$out/answers"
cp /usr/share/OVMF/OVMF_VARS_4M.ms.fd "$out/vars.fd"
qemu-img create -q -f qcow2 "$out/disk.qcow2" 200G
python3 "$here/engine.py" "$out/whoami.json"

vm() { # name of the serial log, more arguments...
  local log="$1"; shift
  swtpm socket --tpm2 --daemon --terminate --tpmstate "dir=$out/tpm" --ctrl "type=unixio,path=$out/tpm/sock"
  qemu-system-x86_64 -enable-kvm -cpu host -m 8G -smp 4 -machine q35,smm=on \
    -global driver=cfi.pflash01,property=secure,value=on \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.secboot.fd \
    -drive "if=pflash,format=raw,unit=1,file=$out/vars.fd" \
    -drive "file=$out/disk.qcow2,if=virtio,discard=unmap" \
    -chardev "socket,id=tpm,path=$out/tpm/sock" -tpmdev emulator,id=tpm0,chardev=tpm -device tpm-tis,tpmdev=tpm0 \
    -nic user,model=virtio-net-pci,hostfwd=tcp:127.0.0.1:2222-:22,hostfwd=tcp:127.0.0.1:18080-:80,hostfwd=tcp:127.0.0.1:18081-:8080 \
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

install() { # name, keep
  echo "=== $1 (keep=$2)"
  printf '%s\n' disk=vda "password=$password" "keep=$2" finish=poweroff > "$out/answers/answers"
  genisoimage -quiet -V HALOS_ANSWERS -o "$out/$1.iso" "$out/answers"
  # A boot index goes before the installed system's own boot entry; "-boot d" doesn't.
  vm "$1" -drive "file=$iso,if=none,id=usb,media=cdrom,readonly=on" -device ide-cd,drive=usb,bootindex=0 \
    -drive "file=$out/$1.iso,format=raw,if=virtio,readonly=on"
  python3 "$here/grub-pick.py" "$out/$1.monitor" "$out/$1.log" || { shot "$1"; tail -n 60 "$out/$1.log"; exit 1; }
  wait_off 1500 "$1"
  grep -a 'Keeping\|Installing on\|halOS: ' "$out/$1.log" || true
}
check() { # stage
  echo "=== $1"
  vm "$1"
  for _ in $(seq 60); do
    if remote true 2> /dev/null; then break; fi
    sleep 5
  done
  shot "$1"
  sshpass -p "$password" scp -q "${opts[@]}" -P 2222 "$here/check.sh" "$out/whoami.json" halos_admin@127.0.0.1:/tmp/ \
    || { echo "halos_admin couldn't sign in" >&2; tail -n 60 "$out/$1.log"; exit 1; }
  remote "echo '$password' | sudo -S -p '' bash /tmp/check.sh $1"
  # From outside, through the firewall.
  curl -sf -m 10 http://127.0.0.1:18080/ | grep '<title>halOS' > /dev/null \
    || { echo "FAIL  the web UI can't be reached over the network" >&2; exit 1; }
  # Only the web service may talk to the engine: it checks who asks.
  ! curl -s -m 10 http://127.0.0.1:18081/ > /dev/null \
    || { echo "FAIL  the engine can be reached over the network" >&2; exit 1; }
  echo "ok    the network reaches the web UI, and not the engine"
  remote "echo '$password' | sudo -S -p '' systemctl poweroff" || true
  wait_off 180 "$1"
}

install install no
check first
check restarted
install reinstall yes
check reinstalled
echo "All of it works."

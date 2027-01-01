#!/bin/bash
# Starts halOS from the network, and from the USB image, in a virtual machine, through the real netboot.xyz, with an empty
# disk in it. Checks that the disk stays untouched, then keeps models and settings on it, then
# installs halOS there and starts that. Needs the network files made for http://10.0.2.2:8000 and
# the image in a registry at port 5000.
# Usage: tests/netboot/run.sh <folder with the network files> <new folder for the logs> [address]
# With an address, the machine loads the files from there, and only the starts are tested.
# With "usb" as the address, only the USB image is tested.
# With "update", the folder holds the image of a newer version, named "edge". An older one, $FROM in
# the public registry, is installed as people do it, updated to the newer one, and taken back.
set -euo pipefail
files="$(realpath "$1")"; mkdir "$2"; out="$(realpath "$2")"
here="$(cd "$(dirname "$0")" && pwd)"
address="${3:-http://10.0.2.2:8000}"
only="${3:-}"
[ "$only" != update ] || address=https://github.com/n4berius/halOS/releases/download/edge
password=vm-test-password
ipxe=https://github.com/ipxe/ipxe/releases/download/v2.0.0/ipxeboot.tar.gz
mkdir "$out/tpm" "$out/tftp" "$out/sb"
truncate -s 200G "$out/disk.img"
python3 "$here/../vm/engine.py" "$out/whoami.json"

curl -fsSL --retry 3 -o "$out/tftp/netboot.xyz.efi" https://github.com/netbootxyz/netboot.xyz/releases/latest/download/netboot.xyz.efi
# netboot.xyz reads this from the local network. It stands for a person choosing Utilities, "Set
# custom menu", typing the address, and then choosing the custom menu.
args="console=ttyS0 console=tty0 systemd.set_credential=halos.admin-password:$password systemd.set_credential=halos.erase-code:4821"
printf '%s\n' '#!ipxe' "set custom_url $address" 'set menu custom-url' 'set halos_pick run' \
  "set halos_args $args" > "$out/tftp/local-vars.ipxe"

python3 -m http.server -d "$files" 8000 > "$out/http.log" 2>&1 &
web=$!
failed=""
trap 'kill "${qemu:-}" "$web" $(jobs -p) 2> /dev/null || true' EXIT

vm() { # name of the logs, firmware, its settings, more arguments...
  local log="$1" code="$2" vars="$3"; shift 3
  [ -e "$out/$vars" ] || cp "/usr/share/OVMF/$vars" "$out/$vars"
  swtpm socket --tpm2 --daemon --terminate --tpmstate "dir=$out/tpm" --ctrl "type=unixio,path=$out/tpm/sock"
  qemu-system-x86_64 -enable-kvm -cpu host -m "${memory:-8G}" -smp 4 -machine q35,smm=on \
    -global driver=cfi.pflash01,property=secure,value=on \
    -drive "if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/$code" \
    -drive "if=pflash,format=raw,unit=1,file=$out/$vars" \
    -drive "file=$out/${disk:-disk.img},format=raw,if=none,id=disk,discard=unmap" -device virtio-blk-pci,drive=disk,serial=test \
    -chardev "socket,id=tpm,path=$out/tpm/sock" -tpmdev emulator,id=tpm0,chardev=tpm -device tpm-tis,tpmdev=tpm0 \
    -device virtio-rng-pci -vga virtio -display none \
    -monitor "unix:$out/$log.monitor,server,nowait" -serial "file:$out/$log.log" "$@" &
  qemu=$!
}
# With a name from the router, which halOS must not take. Not for the public files and the older
# version of the update test: versions before 0.1.4 took such a name.
case "$only" in "" | usb) ports=hostname=named-by-the-router, ;; *) ports="" ;; esac
ports+=hostfwd=tcp:127.0.0.1:2222-:22,hostfwd=tcp:127.0.0.1:18080-:80,hostfwd=tcp:127.0.0.1:18081-:8080
from_net() { # name of the logs
  vm "$1" OVMF_CODE_4M.fd OVMF_VARS_4M.fd -boot n \
    -nic "user,model=virtio-net-pci,tftp=$out/tftp,bootfile=netboot.xyz.efi,$ports"
}
shot() { # name of the logs
  python3 -c 'import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.send(f"screendump {sys.argv[2]} -f png\n".encode()); time.sleep(2)' \
    "$out/$1.monitor" "$out/$1.png" || true
}
opts=(-o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o LogLevel=ERROR -o ConnectTimeout=5 -o PubkeyAuthentication=no)
remote() { sshpass -p "$password" ssh "${opts[@]}" -p 2222 halos_admin@127.0.0.1 "$@"; }
check() { # name of the logs, stage
  echo "=== $1"
  local start=$SECONDS
  for _ in $(seq 90); do
    kill -0 "$qemu" 2> /dev/null || break
    ! grep -qs 'Freezing execution\|Kernel panic' "$out/$1.log" || break
    if remote true 2> /dev/null; then break; fi
    sleep 4
  done
  echo "sign-in works after $((SECONDS - start)) seconds"
  sleep 5; shot "$1"
  sshpass -p "$password" scp -q "${opts[@]}" -P 2222 "$here/check.sh" "$out/whoami.json" "$KEYS"/*.pem halos_admin@127.0.0.1:/tmp/ \
    || { echo "halos_admin couldn't sign in" >&2; tail -n 100 "$out/$1.log"; tail -n 5 "$out/http.log"; exit 1; }
  # Later stages say more about a failure, so they still run.
  remote "echo '$password' | sudo -S -p '' bash /tmp/check.sh $2" || failed=1
  # After these it restarts by itself.
  case "$2" in update* | return* | refuse* | older* | unsigned* | close* | take* | cut* | open*) return ;; esac
  shot "$1"
  curl -sf -m 10 http://127.0.0.1:18080/ | grep '<title>halOS' > /dev/null \
    || { echo "FAIL  the web UI can't be reached over the network" >&2; exit 1; }
  # Only the web service may talk to the engine: it checks who asks.
  ! curl -s -m 10 http://127.0.0.1:18081/ > /dev/null \
    || { echo "FAIL  the engine can be reached over the network" >&2; exit 1; }
}
# The USB image, on a machine that trusts only Microsoft's 2023 key for other systems' loaders, as
# newer ones may. The disk starts empty; the last start is from the disk alone.
from_usb() { # name of the logs
  disk=usb-disk.img vm "$1" OVMF_CODE_4M.secboot.fd vars-2023.fd -nic "user,model=virtio-net-pci,$ports" \
    -device qemu-xhci -drive "file=$out/usb.img,format=raw,if=none,id=usb" \
    -device usb-storage,id=stick,drive=usb,bootindex=0
}
usb() {
  cp "$files/halos-live.img" "$out/usb.img"
  truncate -s 200G "$out/usb-disk.img"
  virt-fw-vars -i /usr/share/OVMF/OVMF_VARS_4M.fd -o "$out/vars-2023.fd" --enroll-microsoft --microsoft-db uefi23 --sb
  # EFI partition at 1 MiB. Adds what the test needs to the first choice of the start menu.
  mcopy -n -i "$out/usb.img@@1M" ::/EFI/fedora/grub.cfg "$out/grub.cfg"
  sed -i "s|iommu=pt quiet|iommu=pt quiet $args|" "$out/grub.cfg"
  mcopy -o -i "$out/usb.img@@1M" "$out/grub.cfg" ::/EFI/fedora/grub.cfg

  from_usb usb; check usb secure
  python3 -c 'import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); s.send(b"device_del stick\n"); time.sleep(3)' "$out/usb.monitor"
  if remote "echo '$password' | sudo -S -p '' sh -c '! ls /dev/sda 2> /dev/null && echo 3 > /proc/sys/vm/drop_caches && cat /usr/bin/* > /dev/null'"; then
    echo "ok    it keeps running without the USB drive"
  else echo "FAIL  it needs the USB drive while it runs"; failed=1; fi
  off usb
  if [ "$(du -k "$out/usb-disk.img" | cut -f 1)" = 0 ]; then echo "ok    the disk is untouched"
  else echo "FAIL  the disk was written to"; failed=1; fi
  from_usb usb-keep; check usb-keep keep; off usb-keep
  from_usb usb-install; check usb-install 'install web'; off usb-install
  disk=usb-disk.img vm usb-installed OVMF_CODE_4M.secboot.fd vars-2023.fd -nic "user,model=virtio-net-pci,$ports"
  check usb-installed installed; off usb-installed
}
off() { # name of the logs
  remote "echo '$password' | sudo -S -p '' systemctl poweroff" || true
  timeout 180 tail --pid="$qemu" -f /dev/null || { shot "$1"; tail -n 60 "$out/$1.log"; echo "the machine didn't turn off" >&2; exit 1; }
}

version_of() { skopeo inspect "$@" | jq -r '.Labels["org.opencontainers.image.version"]'; }
# A key of the test stands in for halOS's own, which only its maker has. The machine gets its public
# half in check.sh. Everything else is as in a release.
export KEYS="$out/keys"
make_keys() {
  local k
  mkdir "$KEYS"
  for k in main spare stranger; do
    openssl ecparam -name prime256v1 -genkey -noout -out "$KEYS/$k.secret"
    openssl ec -in "$KEYS/$k.secret" -pubout -out "$KEYS/$k.pem" 2> /dev/null
  done
}
approve() { # key: approves what "edge" is now, as release.yml does
  local digest version keys="$KEYS"
  digest="$(skopeo inspect --tls-verify=false --format '{{.Digest}}' docker://localhost:5000/halos:edge)"
  version="$(version_of --tls-verify=false docker://localhost:5000/halos:edge)"
  rm -rf "$out/signature"
  # approval.py refuses a stranger's key, so for that one it is told to know it.
  if [ "$1" = stranger ]; then keys="$out/strange"; mkdir -p "$keys"; cp "$KEYS/stranger.pem" "$keys/main.pem"; cp "$KEYS/stranger.pem" "$keys/spare.pem"; fi
  KEYS="$keys" "$here/../../signing/approval.py" image "$version" "$digest" \
    "$("$here/../../signing/approval.py" test-sign "$KEYS/$1.secret" "$("$here/../../signing/approval.py" request image "$version" "$digest")")" "$out/signature"
  skopeo copy -q --preserve-digests --dest-tls-verify=false "oci:$out/signature:signature" "docker://localhost:5000/halos:${digest/:/-}.sig"
}
offer() { # version, [key]: the new image under another number, as "edge"
  python3 "$here/renumber.py" "$files" edge "$1" "$out/renumbered"
  skopeo copy -q --preserve-digests --dest-tls-verify=false "oci:$out/renumbered:edge" docker://localhost:5000/halos:edge
  [ -z "${2:-}" ] || approve "$2"
}
runs() { # name of the logs, version: waits until the machine has restarted into it
  for _ in $(seq 150); do
    # The number of the image: the program's own stays the same in a renumbered one.
    if remote "echo '$password' | sudo -S -p '' bootc status --format=json" 2> /dev/null | jq -e --arg v "$2" '.status.booted.image.version == $v' > /dev/null; then return; fi
    sleep 4
  done
  shot "$1"; tail -n 100 "$out/$1.log"
  remote "echo '$password' | sudo -S -p '' journalctl -b --no-pager -u 'halos*' -n 60" || true
  echo "FAIL  the machine didn't restart into version $2" >&2; exit 1
}
update() {
  local old new
  make_keys
  skopeo copy -q --preserve-digests --dest-tls-verify=false "docker://ghcr.io/n4berius/halos:$FROM" docker://localhost:5000/halos:edge
  # From 0.0.7 on the older one asks for an approval too, also to install itself. Its real one is by
  # halOS's own key, which the machines of the test don't trust.
  approve main
  old="$(version_of --tls-verify=false docker://localhost:5000/halos:edge)"
  new="$(version_of "oci:$files:edge")"
  echo "From $old to $new"
  echo "Download: $("$here/../../scripts/download-size.sh" "docker://ghcr.io/n4berius/halos:$FROM" "oci:$files:edge")"
  [ "$old" != "$new" ] || { echo "Both have the same version, so nobody could tell them apart." >&2; exit 1; }
  from_net fresh; check fresh fresh; off fresh
  [ -z "$failed" ] || { echo "Something above failed." >&2; exit 1; }
  vm updated OVMF_CODE_4M.fd OVMF_VARS_4M.fd -nic "user,model=virtio-net-pci,$ports"
  check updated "before $old"
  offer_new() {
    skopeo copy -q --preserve-digests --dest-tls-verify=false "oci:$files:edge" docker://localhost:5000/halos:edge
    approve main
  }
  offer_new
  check updated "update $new"; runs updated "$new"; check updated "after $new"
  check updated "return $old"; runs updated "$old"; check updated "again $old"
  check updated "update $new"; runs updated "$new"
  offer "$new.1"; check updated "refuse $new"
  offer "$new.2" stranger; check updated "refuse $new"
  offer 0.0.0.1 main; check updated "older $new"
  # Both keys lost: the way out.
  offer "$new.3"; check updated "unsigned $new.3"
  # The main key lost: the spare one approves.
  offer "$new.4" spare; check updated "update $new.4"; runs updated "$new.4"
  check updated "return $new"; runs updated "$new"
  closed "$new"
  off updated
}
# The same on a network without internet: the machine reaches the registry only through halOS Nexus,
# here a stand-in. It still asks for the approval, and still takes nothing older.
closed() { # the version it runs
  local new="$1" port=8900 dir="$out/nexus" nexus
  mkdir "$dir"
  "$here/nexus.py" link "$port" "$dir"
  "$here/nexus.py" "$port" "$dir" "$here/../../engines" 2> "$out/nexus.log" &
  nexus=$!
  sshpass -p "$password" scp -q "${opts[@]}" -P 2222 "$dir/link.json" halos_admin@127.0.0.1:/tmp/
  check updated "close $new"
  offer "$new.5"; check updated "refuse $new"
  offer "$new.6" stranger; check updated "refuse $new"
  offer 0.0.0.2 main; check updated "older $new"
  offer "$new.7" main; check updated "take $new.7"
  for asked in /engines/ /v2/ghcr.io/n4berius/halos/manifests/ /v2/ghcr.io/n4berius/halos/blobs/; do
    if grep -q "GET $asked" "$out/nexus.log"; then echo "ok    Nexus was asked for $asked"
    else echo "FAIL  Nexus wasn't asked for $asked"; failed=1; fi
  done
  kill "$nexus"; wait "$nexus" || true
  check updated "cut $new"
  check updated "open $new"
}

if [ "$only" = update ]; then
  update
  [ -z "$failed" ] || { echo "Something above failed." >&2; exit 1; }
  echo "All of it works."
  exit
fi
if [ "$only" = usb ]; then
  make_keys
  usb
  [ -z "$failed" ] || { echo "Something above failed." >&2; exit 1; }
  echo "All of it works."
  exit
fi
make_keys
if [ $# -lt 3 ]; then approve main; fi
from_net memory; check memory memory; off memory
# 200 GB of nothing: a file without a single written block.
if [ "$(du -k "$out/disk.img" | cut -f 1)" = 0 ]; then echo "ok    the disk is untouched"
else echo "FAIL  the disk was written to"; filefrag -v "$out/disk.img" | head; failed=1; fi

if [ $# -lt 3 ]; then
  # Another system's disk, with LVM: that is in use as soon as halOS starts.
  truncate -s 200G "$out/used.img"
  printf 'label: gpt\nsize=1GiB, type=uefi\nsize=2GiB, type=linux\ntype=lvm\n' | sfdisk -q "$out/used.img"
  loop="$(sudo losetup -Pf --show "$out/used.img")"
  sudo mkfs.vfat -F 32 "${loop}p1" > /dev/null
  sudo mkfs.ext4 -q "${loop}p2"
  sudo pvcreate -q "${loop}p3"
  sudo vgcreate -q other-vg "${loop}p3"
  sudo lvcreate -q -L 20G -n root other-vg
  sudo mkfs.ext4 -q /dev/other-vg/root
  sudo vgchange -q -an other-vg
  sudo losetup -d "$loop"
  disk=used.img from_net replace; check replace replace; off replace
  [ -z "$failed" ] || { echo "Something above failed." >&2; exit 1; }
  disk=used.img vm replaced OVMF_CODE_4M.fd OVMF_VARS_4M.fd -nic "user,model=virtio-net-pci,$ports"
  check replaced replaced; off replaced

  from_net keep; check keep keep; off keep
  from_net kept; check kept kept; off kept
  from_net install; check install install; off install
  vm installed OVMF_CODE_4M.fd OVMF_VARS_4M.fd -nic "user,model=virtio-net-pci,$ports"
  check installed installed; off installed
fi

# The same with Secure Boot on: iPXE's signed loader, then Fedora's, then the kernel.
curl -fsSL --retry 3 "$ipxe" | tar -xz -C "$out/sb"
shim="$out/sb/ipxeboot/x86_64-sb/ipxe-shim.efi"
cat > "$(dirname "$shim")/autoexec.ipxe" <<S
#!ipxe
dhcp
set halos_pick run
set halos_args $args
chain $address/custom.ipxe
S
# With an empty disk, or it would start the halOS that was just installed.
truncate -s 200G "$out/empty.img"
disk=empty.img vm secure OVMF_CODE_4M.secboot.fd OVMF_VARS_4M.ms.fd -boot n \
  -nic "user,model=virtio-net-pci,tftp=$(dirname "$shim"),bootfile=$(basename "$shim"),$ports"
check secure secure; off secure
[ -z "$failed" ] || { echo "Something above failed." >&2; exit 1; }
echo "All of it works."

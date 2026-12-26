#!/bin/bash
# Usage: run.sh <folder with rootfs.squashfs, vmlinuz, initrd.img> <starts> <gap in seconds>
set -euo pipefail
files="$(realpath "$1")"; count="$2" gap="${3#force}"; mkdir -p out; force=""; [ "$gap" = "$3" ] || force=" "
hash="$(sha256sum "$files/rootfs.squashfs" | cut -d ' ' -f 1)"
python3 -m http.server -d "$files" 8000 > /dev/null 2>&1 & web=$!; trap 'kill $web' EXIT
b64() { base64 -w0; }
report="$(b64 <<'U'
[Unit]
Description=Report
[Service]
Type=exec
StandardOutput=file:/dev/ttyS0
StandardError=file:/dev/ttyS0
ExecStart=/bin/bash -c 'timeout 120 systemctl is-system-running --wait >/dev/null; m() { systemctl show -P "$$1" "$$2"; }; echo; echo "REPORT failed=[$$(systemctl --failed --no-legend --plain | cut -d " " -f 1 | tr "\\n" " ")] authselect=$$(m ExecMainStartTimestampMonotonic authselect-apply-changes)-$$(m ExecMainExitTimestampMonotonic authselect-apply-changes) sysinit=$$(m ActiveEnterTimestampMonotonic sysinit.target) avahi=$$(m ExecMainStartTimestampMonotonic avahi-daemon) admin=$$(id -u halos_admin) mdns=$$(busctl get-property org.freedesktop.resolve1 /org/freedesktop/resolve1 org.freedesktop.resolve1.Manager LLMNRHostname | tr -d " ")"; journalctl -b --no-pager -o cat | grep -iE "ordering cycle|Failed to find user|Failed to determine user|unknown user" | sort -u | head -20 | sed "s/^/NOTE /"; ss -lunpH "sport = :5353" | grep -o "users:.*" | sort -u | sed "s/^/PORT /"; systemctl poweroff'
U
)"
drop=""
if [ "$gap" != 0 ]; then drop="systemd.set_credential_binary=systemd.unit-dropin.authselect-apply-changes.service:$(printf '%s\n' '[Service]' "ExecStartPre=/bin/sh -c '${force:-cmp -s /var/lib/authselect/checksum /usr/share/authselect/checksum ||} { mv /etc/nsswitch.conf /etc/nsswitch.off; sleep $gap; mv /etc/nsswitch.off /etc/nsswitch.conf; }'" | b64)"; fi
one() {
  timeout 200 qemu-system-x86_64 -enable-kvm -cpu host -m 4500M -smp 2 -machine q35 -device virtio-rng-pci -display none -no-reboot \
    -nic user,model=virtio-net-pci -serial "file:out/$1.log" -kernel "$files/vmlinuz" -initrd "$files/initrd.img" \
    -append "root=live:http://10.0.2.2:8000/rootfs.squashfs halos.sha256=$hash halos.live rd.neednet=1 ip=dhcp rd.overlay=1 systemd.mask=bootloader-update.service rd.auto=0 rd.shell=0 systemd.hostname=halos iommu=pt console=ttyS0 systemd.set_credential=halos.admin-password:vm-test-password systemd.set_credential_binary=systemd.extra-unit.report.service:$report systemd.wants=report.service $drop" || true
  grep -a -E "REPORT|NOTE|PORT" "out/$1.log" | tr -d '\r' | sed "s/^/$1 /" || { echo "$1 REPORT missing"; tail -n 15 "out/$1.log"; }
}
for i in $(seq "$count"); do one "$i" & while [ "$(jobs -r | wc -l)" -ge 4 ]; do sleep 0.5; done; done
wait $(jobs -p | grep -vx "$web") || true

#!/bin/bash
# Makes the test's disk look like one with another system on it. Usage: old-system.sh make|use
set -euo pipefail
if [ "$1" = make ]; then
  sfdisk -q /dev/vda <<< $'label: gpt\nsize=4GiB\nsize=4GiB\nsize=100GiB\nsize=4GiB'
  udevadm settle
  mkswap -q /dev/vda1
  yes | mdadm --create /dev/md/old --level=1 --raid-devices=2 --metadata=1.2 --assume-clean --run /dev/vda2 /dev/vda4
  mkfs.xfs -q /dev/md/old
  pvcreate -q /dev/vda3; vgcreate -q old /dev/vda3; lvcreate -q -y -L 20G -n root old
  mkfs.xfs -q /dev/old/root
else
  udevadm settle
  swapon /dev/vda1
  lsblk -o NAME,TYPE,FSTYPE,SIZE,MOUNTPOINTS /dev/vda
  # Without these the test would say nothing.
  for type in lvm raid1; do
    lsblk -nro TYPE /dev/vda | grep -x "$type" > /dev/null || { echo "FAIL  the start didn't switch on the old $type" >&2; exit 1; }
  done
  echo "ok    an old system keeps the disk busy"
fi

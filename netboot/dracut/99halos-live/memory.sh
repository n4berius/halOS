#!/bin/sh
# On Strix Halo the GPU may use nearly all memory. The installer works out the same limits and puts
# them on the kernel's command line; here they are set before the GPU's driver loads.
for d in /sys/bus/pci/devices/*; do
    [ "$(cat "$d/vendor") $(cat "$d/device")" = "0x1002 0x1586" ] || continue
    while read -r name kb _; do
        [ "$name" = MemTotal: ] && break
    done < /proc/meminfo
    installed=$(((kb / 1048576 + 31) / 32 * 32))
    gtt=$((installed * 1024 * 31 / 32))
    mkdir -p /run/modprobe.d
    echo "options amdgpu gttsize=$gtt" > /run/modprobe.d/halos-memory.conf
    echo "options ttm pages_limit=$((gtt * 256))" >> /run/modprobe.d/halos-memory.conf
    break
done

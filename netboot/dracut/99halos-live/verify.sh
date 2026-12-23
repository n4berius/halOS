#!/bin/sh
# Refuses a system that isn't the one this start was made for, such as a broken download.
command -v getarg > /dev/null || . /lib/dracut-lib.sh
want="$(getarg halos.sha256=)"
# From the USB image: the copy in memory. From the network: the download.
system=/run/initramfs/squashed.img
[ -e "$system" ] || system=/run/initramfs/livedev
got="$(sha256sum < "$system")"
[ "${got%% *}" = "$want" ] || die "The halOS system is damaged. Restart to try again, or write the USB drive again."
# "/" is a folder in memory laid over the system. A new folder has no SELinux label.
setfattr -n security.selinux -v system_u:object_r:root_t:s0 "$NEWROOT"

#!/bin/sh
# Refuses a system that isn't the one this start was made for, such as a broken download.
command -v getarg > /dev/null || . /lib/dracut-lib.sh
want="$(getarg halos.sha256=)"
got="$(sha256sum < /run/initramfs/livedev)"
[ "${got%% *}" = "$want" ] || die "The halOS download is damaged. Restart to try again."
# "/" is a folder in memory laid over the system. A new folder has no SELinux label.
setfattr -n security.selinux -v system_u:object_r:root_t:s0 "$NEWROOT"

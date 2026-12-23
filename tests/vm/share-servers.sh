#!/bin/bash
# Starts a real SMB and a real NFS server on this machine, with models to copy, for shares.sh. The
# virtual machine reaches them at 10.0.2.2. Needs the packages samba and nfs-kernel-server, and root.
# Usage: share-servers.sh start|stop DIR
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"; dir="$(realpath -m "$2")"
if [ "$1" = stop ]; then
  exportfs -u "127.0.0.1:$dir/nas/llm" || true
  [ ! -e "$dir/smbd.pid" ] || kill "$(cat "$dir/smbd.pid")" || true
  exit
fi
mkdir -p "$dir/private"
PYTHONDONTWRITEBYTECODE=1 PYTHONPATH="$here/../../dev" python3 -c '
import sys, shares_test
shares_test.fill(sys.argv[1])' "$dir/nas"
# Both servers read as somebody else than root.
chmod -R a+rX "$dir"; chmod 700 "$dir/private"
systemctl stop smbd nmbd 2> /dev/null || true
id tester > /dev/null 2>&1 || useradd --no-create-home --shell /usr/sbin/nologin tester
cat > "$dir/smb.conf" <<EOF
[global]
  interfaces = lo
  bind interfaces only = yes
  smb ports = 445
  server min protocol = SMB2
  disable netbios = yes
  map to guest = never
  private dir = $dir/private
  pid directory = $dir
  lock directory = $dir/private
  state directory = $dir/private
  cache directory = $dir/private
  log file = $dir/smbd.log
[llm]
  path = $dir/nas/llm
  read only = yes
EOF
printf 'secret\nsecret\n' | smbpasswd -c "$dir/smb.conf" -s -a tester
smbd -D -s "$dir/smb.conf"
systemctl start nfs-kernel-server
# "insecure" is NFS for a port above 1024, which is where QEMU's network comes from.
exportfs -o ro,insecure,all_squash,no_subtree_check "127.0.0.1:$dir/nas/llm"
echo "SMB: //10.0.2.2/llm (tester, secret)   NFS: 10.0.2.2:$dir/nas/llm"

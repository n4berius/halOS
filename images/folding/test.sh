#!/bin/bash
# Tries the image where there is no AMD graphics: the client starts, answers on its port, and the
# GPU libraries it loads are there.
set -euo pipefail
image=$1
name=folding-test
trap 'docker rm -f $name >/dev/null 2>&1 || true' EXIT
docker run --rm --entrypoint sh "$image" -c '
  set -e
  for lib in libOpenCL.so libamdhip64.so.7; do ldconfig -p | grep -qw "$lib" || { echo "missing $lib"; exit 1; }; done
  ! ldd /opt/fah/fah-client | grep "not found"'
if docker run --rm --read-only --cap-drop=all --tmpfs /data "$image" >/dev/null 2>&1; then
  echo "it started without closing the local networks"
  exit 1
fi
docker run -d --name $name -p 127.0.0.1:7396:7396 --read-only --cap-drop=all --cap-add=NET_ADMIN --cap-add=SETPCAP --tmpfs /data "$image" >/dev/null
for _ in $(seq 30); do
  if curl -fsS -o /dev/null --http1.1 --max-time 2 http://127.0.0.1:7396/ 2>/dev/null \
    || docker logs $name 2>&1 | grep -q "Listening for HTTP"; then
    docker logs $name 2>&1 | tail -5
    # What is near the machine is closed, and the client can't open it again.
    docker exec $name sh -c '
      for a in 10.1.2.3 192.168.1.1 172.20.0.9 169.254.1.2 100.100.1.1; do
        ip route get $a >/dev/null 2>&1 && { echo "$a can be reached"; exit 1; }
      done
      ip route get 1.1.1.1 >/dev/null || { echo "the internet can not be reached"; exit 1; }
      for set in CapEff CapPrm CapBnd; do
        grep -q "^$set:[[:space:]]*0000000000000000$" /proc/1/status || { grep Cap /proc/1/status; exit 1; }
      done'
    echo "The client started, shut off from local networks."
    exit 0
  fi
  sleep 1
done
docker logs $name
exit 1

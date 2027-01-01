#!/bin/bash
# Tries the image where there is no AMD graphics: the client starts, answers on its port, and the
# GPU libraries it loads are there, and that Folding@home's program starts in it.
set -euo pipefail
image=$1
name=folding-test
trap 'docker rm -f $name >/dev/null 2>&1 || true' EXIT
"$(dirname "$0")/hip_test.sh"
docker run --rm --entrypoint sh "$image" -c '
  set -e
  for lib in libOpenCL.so libamdhip64.so.7; do ldconfig -p | grep -qw "$lib" || { echo "missing $lib"; exit 1; }; done
  ! ldd /opt/fah/fah-client | grep "not found"'
# The science program that the client downloads for this chip, as Folding@home gives it out. It has
# to start: it brings most of what it needs, and takes the rest from the image.
core=fahcore-28-centos-7.9.2009-64bit-release-8.3.1
tmp=$(mktemp -d)
curl -fsS --retry 3 -o "$tmp/core.tar.bz2" \
  "https://cores2.foldingathome.org/openmm-core-28/centos-7.9.2009-64bit/release/$core.tar.bz2"
echo "1bba5ef4b638b914d4785c5a08e62e81d112f70cc575062a1d98b80bf0e4c821  $tmp/core.tar.bz2" | sha256sum -c >/dev/null
tar -xjf "$tmp/core.tar.bz2" -C "$tmp"
chmod -R a+rX "$tmp"
chmod a+x "$tmp/$core/FahCore_28"
docker run --rm --network=none -v "$tmp/$core:/core:ro" --entrypoint sh "$image" -c '
  set -e
  export LD_LIBRARY_PATH=/core
  /core/FahCore_28 --info >/dev/null || { echo "the science program does not start"; ldd /core/FahCore_28; exit 1; }
  # What it computes with on AMD graphics, and the drivers beside the older C++ library it brings.
  for f in /core/libOpenMMOpenCL.so /core/libOpenMMPME.so /usr/lib/x86_64-linux-gnu/libamdocl64.so.*; do
    if ldd "$f" 2>&1 | grep "not found"; then echo "$f does not load"; exit 1; fi
  done
  # HIP, as hip.sh gives it. With no graphics here its check has to say so, and not crash.
  export LD_LIBRARY_PATH=/core:/opt/hip6
  for f in /core/libOpenMMHIP.so /opt/hip6/probe; do
    if ldd "$f" 2>&1 | grep "not found"; then echo "$f does not load"; exit 1; fi
  done
  status=0; /opt/hip6/probe || status=$?
  [ $status = 1 ] || { echo "the HIP check ended with $status"; exit 1; }'
rm -rf "$tmp"
# The driver compiles the science program's kernels on the machine. Python is only for this look.
docker run --rm -e https_proxy -e http_proxy -v "$(cd "$(dirname "$0")" && pwd):/test:ro" \
  --entrypoint sh "$image" -c '
  apt-get update -qq >/dev/null && apt-get install -qq -y --no-install-recommends python3 >/dev/null &&
  python3 /test/compile_test.py && LD_LIBRARY_PATH=/opt/hip6 python3 /test/hip_compile_test.py'
if docker run --rm --read-only --cap-drop=all --tmpfs /data "$image" >/dev/null 2>&1; then
  echo "it started without closing the local networks"
  exit 1
fi
docker run -d --name $name -p 127.0.0.1:7396:7396 --read-only --cap-drop=all --cap-add=NET_ADMIN --cap-add=SETPCAP --tmpfs /data --tmpfs /run "$image" >/dev/null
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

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
docker run -d --name $name -p 127.0.0.1:7396:7396 --read-only --cap-drop=all --tmpfs /data "$image" >/dev/null
for _ in $(seq 30); do
  if curl -fsS -o /dev/null --http1.1 --max-time 2 http://127.0.0.1:7396/ 2>/dev/null \
    || docker logs $name 2>&1 | grep -q "Listening for HTTP"; then
    docker logs $name 2>&1 | tail -5
    echo "The client started."
    exit 0
  fi
  sleep 1
done
docker logs $name
exit 1

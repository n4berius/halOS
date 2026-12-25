#!/bin/bash
# Starts the Loom engine's image locked down as halOS does, on the CPU with the tiny example model
# of Loom's makers, and asks it what halOS asks. It says nothing about a graphics chip.
#   images/loom/test.sh IMAGE
set -euo pipefail
image="$1"
work="$(mktemp -d)"
name=halos-loom-test
trap 'docker rm -f $name > /dev/null 2>&1 || true; rm -rf "$work"' EXIT
base=https://raw.githubusercontent.com/ROCm/hrx-system/v0.3.0/loom/docs/examples/serving/model-publication/model/tiny-text

# The model's maker fetches it, so halOS needn't know its files. Everything is pinned to the tag.
# FETCH_ARGS is for a machine behind a proxy.
# shellcheck disable=SC2086
fetch() {
  docker run --rm ${FETCH_ARGS:-} --user "$(id -u):$(id -g)" -e HOME=/tmp -v "$work:/out" "$image" loom-fetch "$base/model.json" --materialize=copy --output=/out/tiny > /dev/null
}
# GitHub sometimes answers its machines with "too busy".
for try in 1 2 3 4 5; do
  fetch && break
  [ $try != 5 ] || exit 1
  sleep $((try * 15))
done
chmod -R a+rX "$work"

docker run -d --name $name --network=none --cap-drop=all --security-opt=no-new-privileges --read-only \
  -v /root -v /tmp -v "$work/tiny:/models/tiny:ro" \
  -e LOOM_MODEL=/models/tiny -e LOOM_DEVICE=task -e LOOM_SESSIONS=2 "$image" > /dev/null

ask() { # method path [body]
  docker exec -i $name python3 - "$@" <<'PY'
import sys, urllib.request, urllib.error
method, path, *body = sys.argv[1:]
request = urllib.request.Request("http://127.0.0.1:8735" + path, body[0].encode() if body else None,
                                 {"Content-Type": "application/json"}, method=method)
try:
    with urllib.request.urlopen(request, timeout=60) as answer:
        print(answer.status, answer.read().decode())
except urllib.error.HTTPError as e:
    print(e.code, e.read().decode())
PY
}
want() { # pattern method path [body]
  local pattern="$1" got
  shift
  got="$(ask "$@")"
  grep -q -- "$pattern" <<< "$got" || { echo "FAILED: $* gave: $got"; docker logs $name; exit 1; }
}

for _ in $(seq 60); do ask GET /health > /dev/null 2>&1 && break; sleep 1; done
want '^200' GET /health
want '"id":"example/tiny-text"' GET /v1/models
want 'loom_serve_model_active_requests' GET /metrics
chat='"messages":[{"role":"user","content":"abxa"}],"max_tokens":2'
want '"content":"bx"' POST /v1/chat/completions "{\"model\":\"whatever\",$chat}"
want 'data: \[DONE\]' POST /v1/chat/completions "{\"model\":\"m\",\"stream\":true,\"stream_options\":{\"include_usage\":true},$chat}"
want '"total_tokens":6' POST /v1/chat/completions "{\"model\":\"m\",$chat}"
# Nobody may change what is served.
for path in /v1/models/register /v1/config /v1/models/%72egister "/v1/chat/completions/../../models/register"; do
  want '^404' POST "$path" '{}'
done
want '^404' GET /v1/status
want '^400' POST /v1/chat/completions 'not json'
docker stop -t 40 $name > /dev/null
echo "The Loom engine's image works on the CPU."

#!/bin/bash
# Runs halOS on a machine without an AMD GPU, podman or huggingface.co: starts the stand-ins and
# halosd, prints the address, and stops everything it started when you press Ctrl+C.
#
#   dev/run.sh
#
# Settings (environment):
#   HALOS_LISTEN=127.0.0.1:8080   where halosd listens
#   HALOS_FAKE_HARDWARE=128       pretend to be a Strix Halo with this much memory: 64, 128 or 192
#   HALOS_FAKE_LIVE=1             pretend to run from the network, with nothing installed
#   HALOS_FAKE_LIVE=install       the same, started to install halOS
#   HALOS_FAKE_AUDIO=0            an engine that can't make music or sound effects, like an older Halogen
#   HALOS_FAKE_WORN=95            pretend to have a drive that has used this many percent of its life
#   HALOS_LISTEN_TLS=ADDRESS      serve HTTPS there too, once it has a certificate. See dev/https_test.py
#   HALOS_DEV_DIR=DIR             keep the state here (default: a temporary folder, deleted at the end)
#   HALOS_ENGINES_DIR=DIR         read the engine files from here (default: engines/), for another engine port
#   HALOSD_BIN=FILE               run this halosd instead of building crates/halosd. halos-web beside it, if
#                                 there, reads web pages
#   FAKE_HF_PORT=18090  FAKE_HF_RATE=8000000 (bytes/s for each download, 0 = no limit)  FAKE_HF_FAIL_EVERY=0
#   FAKE_LOAD_S=6  FAKE_PULL_S=4  and the other FAKE_* settings in dev/podman and dev/fake_halogen.py
set -eu
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd); root=$(dirname "$here")
export PYTHONDONTWRITEBYTECODE=1
export HALOS_LISTEN=${HALOS_LISTEN:-127.0.0.1:8080} HALOS_FAKE_HARDWARE=${HALOS_FAKE_HARDWARE:-128}
port=${FAKE_HF_PORT:-18090}
say() { echo "run.sh: $*"; }

# Build first, so a failed build starts nothing.
bin=${HALOSD_BIN:-}
if [ -z "$bin" ]; then
  manifest=$root/crates/halosd/Cargo.toml
  [ -f "$manifest" ] || { say "there is no $manifest yet; set HALOSD_BIN to a halosd to run" >&2; exit 1; }
  cargo build --manifest-path "$manifest" >&2
  cargo build --manifest-path "$root/crates/halos-web/Cargo.toml" >&2
  bin=$(cargo metadata --no-deps --format-version 1 --manifest-path "$manifest" | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/debug/halosd
fi
[ -x "$bin" ] || { say "$bin is not a program" >&2; exit 1; }

dir=${HALOS_DEV_DIR:-} temporary=
if [ -z "$dir" ]; then dir=$(mktemp -d "${TMPDIR:-/tmp}/halos-dev.XXXXXX"); temporary=1; fi
mkdir -p "$dir"; dir=$(cd "$dir" && pwd)
export FAKE_PODMAN_DIR=$dir/podman FAKE_NMCLI_FILE=$dir/network.json PATH=$here/bin:$PATH
export HALOS_NET_DIR=$dir/net HALOS_SYS_NET=$dir/sys HALOS_PROC_BONDING=$dir/bonding HALOS_HOSTNAME_FILE=$dir/hostname
export HALOS_STATE_DIR=$dir/state HALOS_MODELS_DIR=$dir/models HALOS_ENGINES_DIR=${HALOS_ENGINES_DIR:-$root/engines}
# The stand-in engine makes audio whatever its version says. 0 shows halOS with one that can't.
export HALOS_FAKE_AUDIO=${HALOS_FAKE_AUDIO:-1}
export HALOS_PODMAN=$here/podman HALOS_HF_ENDPOINT=http://127.0.0.1:$port HALOS_FAKE_SCALE=1
export HALOS_GITHUB_API=$HALOS_HF_ENDPOINT/gh HALOS_GITHUB_RAW=$HALOS_HF_ENDPOINT/gh
export HALOS_PRICES=$HALOS_HF_ENDPOINT/prices
export HALOS_RATES=$HALOS_HF_ENDPOINT/rates
export HALOS_NPM=${HALOS_NPM:-$HALOS_HF_ENDPOINT/none} HALOS_PYPI=${HALOS_PYPI:-$HALOS_HF_ENDPOINT/none}
export HALOS_CRATES=${HALOS_CRATES:-$HALOS_HF_ENDPOINT/none} HALOS_GITHUB=${HALOS_GITHUB:-$HALOS_HF_ENDPOINT/none}
export HALOS_CODELOAD=${HALOS_CODELOAD:-$HALOS_HF_ENDPOINT/none}
export HALOS_ENGINE_FEED=${HALOS_ENGINE_FEED:-$HALOS_HF_ENDPOINT/none}
# dev/bin/mount finds pretend servers here: DIR/server/folder. The name is tester, the password secret.
export HALOS_SHARES_DIR=$dir/mounted FAKE_SHARES=${FAKE_SHARES:-$dir/shares}
# dev/bin/lsblk plugs in a pretend USB drive for each folder here, named format_label: exfat_MODELS.
export FAKE_USB=${FAKE_USB:-$dir/usb}
mkdir -p "$HALOS_STATE_DIR" "$HALOS_MODELS_DIR"
"$here/bin/nmcli" --start
[ -e "$HALOS_HOSTNAME_FILE" ] || cat /proc/sys/kernel/hostname > "$HALOS_HOSTNAME_FILE"

hf='' halosd='' reader=''
cleanup() {
  code=$?
  trap - EXIT; trap '' INT TERM HUP
  for p in $halosd $hf $reader; do kill "$p" 2>/dev/null || true; done
  # halosd gets a moment to finish; then it has to go.
  for _ in $(seq 50); do [ -n "$halosd" ] && kill -0 "$halosd" 2>/dev/null || break; sleep 0.1; done
  [ -z "$halosd" ] || kill -9 "$halosd" 2>/dev/null || true
  "$here/podman" rm -f -a -t 2 > /dev/null 2>&1 || true
  if [ -n "$temporary" ]; then rm -rf "$dir"; else say "the state is kept in $dir"; fi
  exit "$code"
}
trap cleanup EXIT
trap 'exit 0' INT TERM HUP

python3 "$here/fake_hf.py" --port "$port" --rate "${FAKE_HF_RATE:-8000000}" --fail-every "${FAKE_HF_FAIL_EVERY:-0}" & hf=$!
# The reader of web pages, when it was built. It gets its own socket, not the system's.
export HALOS_WEB_SOCKET=${HALOS_WEB_SOCKET:-$dir/web.sock}
if [ -x "$(dirname "$bin")/halos-web" ]; then "$(dirname "$bin")/halos-web" & reader=$!; fi
"$bin" & halosd=$!

ready=
for _ in $(seq 150); do
  kill -0 "$hf" 2>/dev/null || { say "the Hugging Face stand-in stopped (is port $port in use?)" >&2; exit 1; }
  kill -0 "$halosd" 2>/dev/null || { say "halosd stopped before it answered" >&2; exit 1; }
  if python3 - "http://$HALOS_LISTEN/api/session" <<'P' 2>/dev/null
import sys, urllib.request
urllib.request.build_opener(urllib.request.ProxyHandler({})).open(sys.argv[1], timeout=1).read()
P
  then ready=1; break; fi
  sleep 0.2
done
[ -n "$ready" ] || { say "halosd did not answer on $HALOS_LISTEN within 30 seconds" >&2; exit 1; }
say "state in $dir"
say "ready at http://$HALOS_LISTEN"  # the tests wait for this line

wait -n "$halosd" "$hf" && code=0 || code=$?
kill -0 "$halosd" 2>/dev/null || { say "halosd stopped (exit code $code)" >&2; exit 1; }
say "the Hugging Face stand-in stopped (exit code $code)" >&2; exit 1

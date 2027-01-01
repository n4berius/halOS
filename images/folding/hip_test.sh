#!/bin/bash
# Tries hip.sh's choices with made-up logs and a check that answers as told. Needs no graphics.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
top=$(mktemp -d)
watcher=
trap '[ -z "$watcher" ] || kill "$watcher" 2>/dev/null || true; rm -rf "${top:?}"' EXIT

n=0
# A place of its own for each case, and a check that ends with the given code.
fresh() {
  n=$((n + 1))
  export HIP_DIR=$top/$n/hip HIP_DATA=$top/$n/data HIP_LINKS=$top/$n/run/hip
  mkdir -p "$HIP_DIR" "$HIP_DATA/work" "$top/$n/run"
  echo one >"$HIP_DIR/build"
  touch "$HIP_DIR/libamdhip64.so.6"
  printf '#!/bin/sh\nexit %s\n' "${1:-0}" >"$HIP_DIR/probe"
  chmod +x "$HIP_DIR/probe"
}
unit() { # name platform
  mkdir -p "$HIP_DATA/work/$1"
  echo "01:00:00:  Configuring platform $2" >"$HIP_DATA/work/$1/logfile_01.txt"
}
check() { bash "$here/hip.sh" check >/dev/null; }
watch() {
  bash "$here/hip.sh" watch >/dev/null &
  watcher=$!
}
on() { [ -e "$HIP_LINKS/libamdhip64.so.6" ]; }
must() { "$@" || { echo "failed, line ${BASH_LINENO[0]}: $*"; exit 1; }; }
not() { ! "$@"; }

fresh; check; must on
fresh 1; check; must not on; must not test -e "$HIP_DATA/hip-off"
# Work begun with OpenCL is carried on with it, and HIP comes with the next.
fresh; unit a OpenCL; check; must not on
watch; sleep 2; must not on
touch "$HIP_DATA/work/a/wuresults_01.dat"; sleep 3; must on
kill "$watcher"
# Work begun with HIP keeps it.
fresh; unit a HIP; check; must on
# A failure with HIP turns it off for good. One with OpenCL, or a stop, doesn't.
fresh
printf '%s\n' '01:00:00:I1:WU1:  Configuring platform HIP' '01:00:01:I1:WU1:Core returned INTERRUPTED (102)' \
  '01:00:02:I1:WU2:  Configuring platform OpenCL' '01:00:03:E :WU2:Core returned BAD_WORK_UNIT (114)' >"$HIP_DATA/log.txt"
check; must on
watch
echo '01:00:04:E :WU1:Core returned FAILED_2 (1)' >>"$HIP_DATA/log.txt"
sleep 7; must not on; must test -e "$HIP_DATA/hip-off"; must not kill -0 "$watcher" 2>/dev/null
watcher=
: >"$HIP_DATA/log.txt"; check; must not on
# Other HIP parts are tried afresh.
echo two >"$HIP_DIR/build"; check; must on
echo "HIP is chosen as it should be."

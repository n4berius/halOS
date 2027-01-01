#!/bin/bash
# Gives the science program AMD's HIP, which should compute faster than OpenCL, but only while that
# can't cost any work. The program finds HIP through links in $links, which is on its library path.
# Without them HIP doesn't load and it computes with OpenCL, as before.
#
#   halos-hip check   decides once. start.sh runs it before the client.
#   halos-hip watch   decides again every second, while the client runs.
#
# HIP is taken away when:
# - its check on the graphics fails;
# - a piece of work already underway was started with OpenCL: one started with one of the two may
#   not be carried on with the other;
# - a piece of work fails while computing with HIP. It then stays off, until an image with other HIP
#   parts arrives.
set -uo pipefail
hip=${HIP_DIR:-/opt/hip6}
data=${HIP_DATA:-/data}
links=${HIP_LINKS:-/run/hip}
off=$data/hip-off

# What the science program was last told to compute with, from its log.
platform() {
  grep -oE 'Configuring platform (HIP|OpenCL)' "$1" 2>/dev/null | tail -n 1 | awk '{print $3}'
}

# Whether a piece of work that is not finished was computed with OpenCL.
opencl_underway() {
  local dir
  for dir in "$data"/work/*/; do
    [ -e "${dir}wuresults_01.dat" ] && continue
    [ "$(platform "${dir}logfile_01.txt")" = OpenCL ] && return 0
  done
  return 1
}

# Whether the client's log shows a failure of a piece of work that was using HIP.
hip_failed() {
  awk '
    match($0, /:WU[0-9]+:/) {
      unit = substr($0, RSTART, RLENGTH)
      if ($0 ~ /Configuring platform (HIP|OpenCL)/) using_hip[unit] = ($0 ~ /platform HIP/)
      else if (using_hip[unit] && $0 ~ /:Core returned / &&
               $0 !~ /Core returned (FINISHED_UNIT|INTERRUPTED|CORE_RESTART) /) failed = 1
    }
    END { exit !failed }' "$data/log.txt" 2>/dev/null
}

allow() {
  local lib
  mkdir -p "$links" || return
  for lib in "$hip"/*.so.*; do
    [ -e "$links/${lib##*/}" ] || ln -s "$lib" "$links/${lib##*/}"
  done
}

take() {
  rm -f "${links:?}"/*.so.* 2>/dev/null
}

turn_off() {
  cat "$hip/build" >"$off"
  take
  echo "HIP is off from now on: $1. Folding goes on with OpenCL."
}

is_off() {
  [ -e "$off" ] && cmp -s "$off" "$hip/build"
}

case ${1:-} in
check)
  take
  rm -f "${links:?}.ok"
  if is_off; then
    echo "HIP is off, after it failed here before. Folding uses OpenCL."
    exit 0
  fi
  LD_LIBRARY_PATH=$hip timeout -k 5 30 "$hip/probe"
  result=$?
  if [ "$result" = 124 ] || [ "$result" = 137 ]; then
    turn_off "its check got no answer"
  elif [ "$result" != 0 ]; then
    echo "HIP does not work here. Folding uses OpenCL."
  elif hip_failed; then
    turn_off "a piece of work failed with it"
  else
    mkdir -p "$links" && touch "$links.ok"
    if opencl_underway; then
      echo "HIP works, and starts with the next piece of work: this one began with OpenCL."
    else
      allow
      echo "HIP is on."
    fi
  fi
  ;;
watch)
  [ -e "$links.ok" ] || exit 0
  tick=0
  while sleep 1; do
    if [ $((tick++ % 5)) = 0 ] && hip_failed; then
      turn_off "a piece of work failed with it"
      exit 0
    fi
    if opencl_underway; then take; else allow; fi
  done
  ;;
*)
  echo "usage: halos-hip check|watch" >&2
  exit 2
  ;;
esac

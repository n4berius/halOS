#!/bin/bash
# For the page where an engine file waits for its approval: every line that differs from the version
# that was approved last, as Markdown. That is the file as it was when its approval, <file>.sig, last
# changed on this branch. Needs the whole history (fetch-depth: 0).
#
#   scripts/engine-diff.sh engines/halogen.json...
set -euo pipefail
cd "$(dirname "$0")/.."
old="$(mktemp -d)"
trap 'rm -rf "$old"' EXIT

# Prints the approved version's place, if there is one whose approval fits it.
approved() {
  local f="$1" at
  at="$(git log -1 --format=%H -- "$f.sig")"
  [ -n "$at" ] || return 1
  mkdir -p "$old/$(dirname "$f")"
  git show "$at:$f" > "$old/$f" 2> /dev/null || return 1
  git show "$at:$f.sig" > "$old/$f.sig" 2> /dev/null || return 1
  [ -z "$(signing/approval.py engine-missing "$old/$f")" ] || return 1
  echo "$at"
}

for f in "$@"; do
  echo
  # An older version that is offered for the first time is compared with the engine's newest.
  base="$f"
  if [[ "$f" == engines/versions/* ]] && ! approved "$f" > /dev/null; then
    base="engines/$(basename "$(dirname "$f")").json"
  fi
  if ! at="$(approved "$base")"; then
    echo "**$f**: there is no approved version to compare it with. Read the whole file."
    continue
  fi
  lines="$(diff -u --label "approved ($base at ${at::7})" --label "to approve ($f)" "$old/$base" "$f" || true)"
  if [ -z "$lines" ]; then
    echo "**$f** is the same as the version approved in ${at::7}."
    continue
  fi
  echo "**$f**: every change since $base as approved in ${at::7}"
  echo
  # A fence longer than any in the file, so that nothing in it can end the block and add words of its own.
  fence='```'
  while grep -qF -- "$fence" <<< "$lines"; do fence+='`'; done
  echo "${fence}diff"
  # The page takes about a megabyte.
  if [ "${#lines}" -gt 400000 ]; then
    printf '%s\n' "${lines::400000}"
    echo "$fence"
    echo
    echo "**This is not all of it: the changes are too long to show here.** Compare the file by hand before you approve."
  else
    printf '%s\n' "$lines"
    echo "$fence"
  fi
done

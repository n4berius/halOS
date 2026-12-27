#!/bin/bash
# For the page where an engine file waits for its approval: every line that differs from the version
# that was approved last, as Markdown. That is the newest version of the file on this branch whose
# approval, <file>.sig, fits it. Without one, the whole file. Needs the whole history (fetch-depth: 0).
#
#   scripts/engine-diff.sh engines/halogen.json...
set -euo pipefail
cd "$(dirname "$0")/.."
old="$(mktemp -d)"
trap 'rm -rf "$old"' EXIT

# Prints where the newest version is whose approval fits it, if there is one.
approved() {
  local f="$1" at missing
  mkdir -p "$old/$(dirname "$f")"
  for at in $(git log --format=%H -- "$f.sig"); do
    git show "$at:$f" > "$old/$f" 2> /dev/null || continue
    git show "$at:$f.sig" > "$old/$f.sig" 2> /dev/null || continue
    # A check that fails says nothing about the approval.
    missing="$(signing/approval.py engine-missing "$old/$f")" || continue
    [ -z "$missing" ] || continue
    echo "$at"
    return 0
  done
  return 1
}

# A block with a fence longer than any in it, so that nothing in it can end it and add words of its own.
block() { # kind, text
  local fence='```'
  while grep -qF -- "$fence" <<< "$2"; do fence+='`'; done
  printf '%s%s\n%s\n%s\n' "$fence" "$1" "$2" "$fence"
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
    echo
    block json "$(cat "$f")"
    continue
  fi
  lines="$(diff -u --label "approved ($base at ${at::7})" --label "to approve ($f)" "$old/$base" "$f" || true)"
  if [ -z "$lines" ]; then
    echo "**$f** is the same as the version approved in ${at::7}."
    continue
  fi
  echo "**$f**: every change since $base as approved in ${at::7}"
  echo
  block diff "$lines"
done

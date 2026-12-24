#!/bin/bash
# How much a machine downloads for an update: the layers of the new image that the old one doesn't have.
# Usage: scripts/download-size.sh <old> <new>     addresses as Skopeo takes them, such as docker://… or oci:…
set -euo pipefail
layers() { skopeo inspect --raw "$1" | jq -r '.layers[] | "\(.digest) \(.size)"' | sort -u; }
old="$(mktemp)"; new="$(mktemp)"; trap 'rm -f "$old" "$new"' EXIT
layers "$1" > "$old"; layers "$2" > "$new"
awk 'NR == FNR { have[$1] = 1; next } { n++; all += $2 } !($1 in have) { m++; get += $2 }
  END { printf "%d of %d MB, in %d of %d layers\n", get / 1e6, all / 1e6, m, n }' "$old" "$new"

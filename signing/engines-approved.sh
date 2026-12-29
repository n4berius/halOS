#!/bin/bash
# Stops with an error unless every engine file in a folder has an approval that fits it. A release
# takes these files along, so it asks this first. Usage: signing/engines-approved.sh <folder>
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
files=("$1"/*.json)
[ -e "${files[0]}" ] || { echo "There are no engine files in $1."; exit 1; }
if ! missing="$(python3 -I "$here/approval.py" engine-missing "${files[@]}" 2>&1)"; then
  echo "The approvals of the engine files can't be read:"; echo "$missing"; exit 1
fi
if [ -n "$missing" ]; then
  echo "These engine files have no approval that fits them. Approve them first, in the Engines workflow:"
  echo "$missing"; exit 1
fi
echo "Every engine file has its approval (${#files[@]})."

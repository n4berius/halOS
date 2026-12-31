#!/bin/bash
# Runs inside the installed system, as root, while share-servers.sh serves on the machine around it.
# Usage: shares.sh PASSWORD-OF-halos_admin PATH-OF-THE-NFS-SHARE
set -uo pipefail
failed=0
cookies="$(mktemp)"; trap 'rm -f "$cookies"' EXIT
api() { # method, path, JSON to send
  curl -s -m 60 -b "$cookies" -c "$cookies" -X "$1" -H 'Content-Type: application/json' -H 'x-halos: 1' "http://127.0.0.1/api/$2" ${3:+-d "$3"}
}
is() { # description, JSON, jq filter
  if jq -e "$3" <<< "$2" > /dev/null 2>&1; then echo "ok    $1"
  else echo "FAIL  $1: $2"; failed=1; fi
}
copy() { # share, folder
  local job said
  job="$(api POST "shares/$1/copy" "{\"path\": \"$2\", \"name\": \"Loom package\"}" | jq -r .job)"
  for _ in $(seq 90); do
    said="$(api GET overview | jq -c ".jobs[] | select(.id == \"$job\")")"
    case "$(jq -r .state <<< "$said")" in done | failed) break ;; esac
    sleep 2
  done
  echo "$said"
}
loom=hub/models--loom-examples--Qwen3-4B-loom
# The machine lets people in over SSH before its web service answers.
for _ in $(seq 60); do
  curl -s -m 5 -o /dev/null http://127.0.0.1/ && break
  sleep 2
done
is "halos_admin signs in" "$(api POST login "{\"name\": \"halos_admin\", \"password\": \"$1\"}")" '.state == "ready"'
smb='{"kind": "smb", "server": "10.0.2.2", "folder": "llm", "user": "tester", "password": '
is "SMB: a wrong password is refused with a reason" "$(api PUT shares "$smb\"wrong\"}")" '.error | test("accept this name and password")'
is "SMB: a folder that isn't there" "$(api PUT shares "${smb/llm/nothing}\"secret\"}")" '.error | test("no shared folder")'
said="$(api PUT shares "$smb\"secret\"}")"; id="$(jq -r .id <<< "$said")"
is "SMB: connects" "$said" '.name == "llm on 10.0.2.2"'
is "SMB: lists the models" "$(api GET "shares/$id/models")" '[.models[].path] | index("My tune")'
is "SMB: a model is copied" "$(copy "$id" "$loom/blobs")" '.state == "done"'
for m in $(api GET models | jq -r '.installed[] | select(.source == "local") | .id'); do
  is "the engine's account owns the copy" "\"$(stat -c %U "/var/lib/halos/models/$m")\"" '. == "halos-engine"'
  is "the copy has the same label as a download" "\"$(stat -c %C "/var/lib/halos/models/$m" | cut -d: -f3) $(matchpathcon -n "/var/lib/halos/models/$m" | cut -d: -f3)\"" 'split(" ") | .[0] == .[1]'
  api DELETE "models/$m" > /dev/null
done
said="$(api PUT shares "{\"kind\": \"nfs\", \"server\": \"10.0.2.2\", \"folder\": \"$2\", \"user\": \"\", \"password\": \"\"}")"; id="$(jq -r .id <<< "$said")"
is "NFS: connects" "$said" '.kind == "nfs"'
there="$(api GET "shares/$id/models")"
is "NFS: finds a model behind links" "$there" '.models | any(.path == "'"$loom"'/snapshots/0a1b" and .format == "loom")'
is "NFS: a link to the machine's own files isn't followed" "$there" '(.models | length > 0) and all(.models[]; .path | startswith("Links") | not)'
is "NFS: the model is copied" "$(copy "$id" "$loom/snapshots/0a1b")" '.state == "done"'
is "shares are read-only, without programs" "\"$(findmnt -rno OPTIONS -t nfs4,cifs | grep -vcE '^ro,nosuid,nodev,noexec')\"" '. == "0"'
is "no password is left in a file" "\"$(find /run/halos/shares -maxdepth 1 -type f | wc -l)\"" '. == "0"'
for s in $(api GET shares | jq -r '.[].id'); do api DELETE "shares/$s" > /dev/null; done
is "nothing stays connected" "\"$(findmnt -rn -t nfs4,cifs | wc -l)\"" '. == "0"'
journalctl -b --no-pager | grep 'avc.*denied' | grep -E 'cifs|nfs|halosd' && echo "note  SELinux refused something above"
exit "$failed"

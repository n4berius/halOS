#!/bin/bash
# Runs inside the installed system, as root, with a restart after each. Usage: iommu.sh change|off|on
set -uo pipefail
failed=0
ok() { # description, shell command
  local out
  if out="$(bash -o pipefail -c "$2" 2>&1)"; then echo "ok    $1"; else echo "FAIL  $1: $out"; failed=1; fi
}
# The newest release may have no approval yet, as before 0.0.7, and this isn't about that.
# shellcheck disable=SC2317,SC2329
look() {
  echo '{"default":[{"type":"insecureAcceptAnything"}]}' > /run/any.json
  unshare --mount sh -c 'mount --bind /run/any.json /etc/containers/policy.json && halos update' > /tmp/said
}
export -f look
case "$1" in
  change)
    ok "the IOMMU is on" "! grep -w amd_iommu=off /proc/cmdline"
    ok "it can be turned off" "halos iommu off"
    ok "that waits for a restart" "halos iommu | tee /dev/stderr | jq -e '.off_next and (.off | not)'"
    ok "it doesn't look like an update" "bootc status --format=json | jq -e .status.staged.image && look && ! grep waits /tmp/said"
    ok "it can be taken back" "halos iommu on && halos iommu | jq -e '.off_next | not' && [ ! -e /run/ostree/staged-deployment ]"
    ok "and turned off again" "halos iommu off"
    ;;
  off)
    ok "the machine started with the IOMMU off" "grep -w amd_iommu=off /proc/cmdline && halos iommu | jq -e '.off and .off_next'"
    ok "the start menu has the way back" "grep -L amd_iommu=off /boot/loader/entries/*.conf | grep ."
    ok "it can be turned on again" "halos iommu on && halos iommu | jq -e '.off and (.off_next | not)'"
    ;;
  on)
    ok "the machine started with the IOMMU on" "! grep -w amd_iommu=off /proc/cmdline && halos iommu | jq -e '(.off or .off_next) | not'"
    ;;
esac
exit "$failed"

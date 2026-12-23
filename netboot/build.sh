#!/bin/bash
# Makes the network start's files in output/netboot. Needs root, Podman and the halOS image.
# Usage: netboot/build.sh <address>         the address they will be served from
#        netboot/build.sh <address> menu    only writes the menu again, for another address
set -euo pipefail
cd "$(dirname "$0")/.."
base="${1:?usage: netboot/build.sh <address> [menu]}"
image="${HALOS_IMAGE:-ghcr.io/n4berius/halos:edge}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)"
out=output/netboot
mkdir -p "$out"
if [ "${2:-}" != menu ]; then
  podman build -t localhost/halos-netboot -f netboot/Containerfile --build-arg "HALOS_IMAGE=$image" .
  podman run --rm --privileged --security-opt label=disable -v "$PWD/$out:/out" \
    --mount "type=image,source=$image,target=/image,rw=true" \
    localhost/halos-netboot bash /usr/libexec/halos-pack ghcr.io/n4berius/halos:edge
  chmod a+r "$out"/*
fi
hash="$(sha256sum "$out/rootfs.squashfs" | cut -d ' ' -f 1)"
sed -e "s|@BASE@|$base|g" -e "s|@VERSION@|$version|g" -e "s|@SHA256@|$hash|g" netboot/custom.ipxe > "$out/custom.ipxe"
# A file of a GitHub release has to be smaller than 2 GiB.
[ "$(stat -c %s "$out/rootfs.squashfs")" -lt 2147483648 ] || { echo "rootfs.squashfs is too large" >&2; exit 1; }
ls -l "$out"

#!/bin/bash
# Makes the network start's files in output/netboot, and halos-live.img, a USB image that does the
# same without a network. Needs root, Podman and the halOS image.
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
    --mount "type=image,source=$image,target=/image" \
    localhost/halos-netboot \
    bash -c 'bash /usr/libexec/halos-pack ghcr.io/n4berius/halos:edge && bash /usr/libexec/halos-usb/usb "$1"' - "$version"
  chmod a+r "$out"/*
fi
hash="$(sha256sum "$out/rootfs.squashfs" | cut -d ' ' -f 1)"
sed -e "s|@BASE@|$base|g" -e "s|@VERSION@|$version|g" -e "s|@SHA256@|$hash|g" netboot/custom.ipxe > "$out/custom.ipxe"
# A file of a GitHub release has to be smaller than 2 GiB.
for f in rootfs.squashfs halos-live.img; do
  [ "$(stat -c %s "$out/$f")" -lt 2147483648 ] || { echo "$f is too large" >&2; exit 1; }
done
ls -l "$out"

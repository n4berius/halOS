#!/bin/bash
# Builds the system image and the USB image. Needs root and Podman.
# Usage: scripts/build.sh [image|usb]     (nothing: both)
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=versions.env
. ./versions.env
TARGET=ghcr.io/n4berius/halos:edge
step="${1:-all}"
base="${HALOS_BASE:-$FEDORA_BOOTC_IMAGE}"

if [ "$step" = image ] || [ "$step" = all ]; then
  podman build -t "$TARGET" -f image/Containerfile \
    --build-arg "FEDORA_BOOTC_IMAGE=$base" --build-arg "RUST_IMAGE=$RUST_IMAGE" --build-arg "NODE_IMAGE=$NODE_IMAGE" \
    --label "org.opencontainers.image.version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)" \
    --label org.opencontainers.image.source=https://github.com/n4berius/halOS .
fi
if [ "$step" = usb ] || [ "$step" = all ]; then
  netboot/build.sh https://github.com/n4berius/halOS/releases/download/edge
  mv -v output/netboot/halos-live.img output/halos.img
fi

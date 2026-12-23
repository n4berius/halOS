#!/bin/bash
# Builds the system image, the installer and the USB image. Needs root and Podman.
# Usage: scripts/build.sh [image|installer|iso]     (nothing: all three, in that order)
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=versions.env
. ./versions.env
TARGET=ghcr.io/n4berius/halos:edge
INSTALLER=localhost/halos-installer
step="${1:-all}"
base="${HALOS_BASE:-$FEDORA_BOOTC_IMAGE}"

if [ "$step" = image ] || [ "$step" = all ]; then
  podman build -t "$TARGET" -f image/Containerfile \
    --build-arg "FEDORA_BOOTC_IMAGE=$base" --build-arg "RUST_IMAGE=$RUST_IMAGE" --build-arg "NODE_IMAGE=$NODE_IMAGE" \
    --build-arg "CRUN_PIN_URL=$CRUN_PIN_URL" --build-arg "CRUN_PIN_SHA256=$CRUN_PIN_SHA256" \
    --label "org.opencontainers.image.version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)" \
    --label org.opencontainers.image.source=https://github.com/n4berius/halOS .
fi
if [ "$step" = installer ] || [ "$step" = all ]; then
  podman build -t "$INSTALLER" -f installer/Containerfile \
    --build-arg "FEDORA_BOOTC_IMAGE=$base" --build-arg "TARGET_IMAGE=$TARGET" .
fi
if [ "$step" = iso ] || [ "$step" = all ]; then
  mkdir -p output
  podman run --rm --privileged --security-opt label=disable \
    -v /dev:/dev -v /var/lib/containers/storage:/var/lib/containers/storage -v "$PWD/output:/output" \
    "$IMAGE_BUILDER" build --bootc-ref "$INSTALLER" --bootc-installer-payload-ref "$TARGET" \
    --bootc-default-fs xfs --output-dir /output generic-iso
  find output -name '*.iso' -exec mv -v {} output/halos.iso \;
fi

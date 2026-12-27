#!/bin/bash
# Builds the system image and the USB image. Needs root and Podman.
# Usage: scripts/build.sh [image|usb]     (nothing: both)
#        scripts/build.sh patch <image> <version>     the image with Fedora's security fixes
set -euo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=versions.env
. ./versions.env
TARGET=ghcr.io/n4berius/halos:edge
step="${1:-all}"
base="${HALOS_BASE:-$FEDORA_BOOTC_IMAGE}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)"
labels=(--label org.opencontainers.image.source=https://github.com/n4berius/halOS)
[ -z "${HALOS_COMMIT:-}" ] || labels+=(--label "org.opencontainers.image.revision=$HALOS_COMMIT")

# Splits the image into a layer for each package, so that an update downloads only what changed.
# There must be more layers than packages: otherwise they are grouped by how often each one changed
# lately, and the groups differ from week to week. The fixed date keeps equal files in equal layers.
split() { # image, name of the result
  local work root
  rm -rf output/split; mkdir -p output/split
  # A folder shared by packages is in the layer of each, with a date. The newest one makes that the date
  # of the package. Podman drops such dates when it saves an image, so they are set here, in a container.
  work="$(podman create "$1")"; root="$(podman mount "$work")"
  find "$root" -xdev -type d -exec touch {} +
  CHUNKAH_CONFIG_STR="$(podman image inspect "$1" --format '{{json .Config}}')" SOURCE_DATE_EPOCH=1767225600 \
    podman run --rm --security-opt label=disable -v "$root:/chunkah:ro" -v "$PWD/output/split:/out" \
      -e CHUNKAH_CONFIG_STR -e SOURCE_DATE_EPOCH "$CHUNKAH_IMAGE" build --max-layers 450 --output oci:/out/image
  podman rm -f "$work" > /dev/null
  podman rmi -f "$1" > /dev/null
  skopeo copy -q oci:output/split/image "containers-storage:$2"
  rm -rf output/split
  echo "$2 has $(podman inspect "$2" | jq '.[0].RootFS.Layers | length') layers"
}

if [ "$step" = image ] || [ "$step" = all ]; then
  podman build -t localhost/halos-whole -f image/Containerfile --build-arg "HALOS_VERSION=$version" \
    --build-arg "FEDORA_BOOTC_IMAGE=$base" --build-arg "RUST_IMAGE=$RUST_IMAGE" --build-arg "NODE_IMAGE=$NODE_IMAGE" \
    --label "org.opencontainers.image.version=$version" "${labels[@]}" .
  split localhost/halos-whole "$TARGET"
fi
if [ "$step" = patch ]; then
  podman build -t localhost/halos-whole -f image/Patch.containerfile \
    --build-arg "HALOS_IMAGE=${2:?which image?}" --build-arg "HALOS_VERSION=${3:?which version?}" \
    --label "org.opencontainers.image.version=$3" "${labels[@]}" .
  split localhost/halos-whole "$TARGET"
fi
if [ "$step" = usb ] || [ "$step" = all ]; then
  netboot/build.sh https://github.com/n4berius/halOS/releases/download/edge
  mv -v output/netboot/halos-live.img output/halos.img
fi

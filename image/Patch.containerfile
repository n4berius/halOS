# A security patch: a published halOS with Fedora's security fixes, and nothing else changed.
# Built by scripts/build.sh patch.
ARG HALOS_IMAGE
FROM ${HALOS_IMAGE} AS os
ARG HALOS_VERSION
RUN set -eu; \
    loaders() { rpm -q grub2-efi-x64 shim-x64 bootupd; }; \
    rpm -qa | sort > /tmp/before; had="$(loaders)"; \
    dnf -y --refresh --setopt=install_weak_deps=False upgrade --security; \
    : 'A new kernel is installed beside the old one, but an image has only one.'; \
    if [ "$(rpm -q kernel-core | wc -l)" -gt 1 ]; then dnf -y remove --oldinstallonly --limit=1; fi; \
    for d in /usr/lib/modules/*; do rpm -q "kernel-core-${d##*/}" > /dev/null || rm -rf "$d"; done; \
    rpm -qa | sort > /tmp/after; \
    ! cmp -s /tmp/before /tmp/after || { echo 'Fedora has no security fixes for it.' >&2; exit 1; }; \
    echo 'Changed packages:'; diff /tmp/before /tmp/after || true; \
    rm -f /tmp/before /tmp/after; \
    dnf clean all; rm -rf /var/log/dnf5.log /var/lib/dnf /var/cache/libdnf5 /run/dnf /usr/share/doc/* /usr/share/man/* /usr/share/info/*; \
    : 'The start loaders are installed from a list that says which versions there are.'; \
    if [ "$(loaders)" != "$had" ]; then bootupctl backend generate-update-metadata; cat /usr/lib/bootupd/updates/EFI.json; echo; fi; \
    find /boot -mindepth 1 -delete; \
    kver="$(ls /usr/lib/modules)"; \
    : 'The first system starts without a version in its name, as in the Containerfile.'; \
    sed -i 's/^NAME=.*/NAME=halOS/; s/^PRETTY_NAME=.*/PRETTY_NAME=halOS/' /usr/lib/os-release; \
    rm -f /etc/system-release; echo 'halOS release' > /etc/system-release; \
    DRACUT_NO_XATTR=1 dracut --reproducible --no-hostonly -f "/usr/lib/modules/$kver/initramfs.img" "$kver"; \
    echo "$HALOS_VERSION" > /usr/share/halos/version; \
    sed -i "s/^PRETTY_NAME=.*/PRETTY_NAME=\"$(halos version)\"/" /usr/lib/os-release; halos version; \
    : 'A folder shared by packages is in the layer of each, with a date. The newest one makes that the date of the package.'; \
    find /usr /etc /var -xdev -type d -exec touch {} +; \
    bootc container lint

FROM scratch
COPY --from=os / /
LABEL containers.bootc=1 ostree.bootable=true
STOPSIGNAL SIGRTMIN+3
CMD ["/sbin/init"]

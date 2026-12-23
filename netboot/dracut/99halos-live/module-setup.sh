#!/bin/bash
# Added only to the network start's initramfs. See netboot/Containerfile.
check() { return 255; }
depends() { echo livenet; }
install() {
    inst_multiple sha256sum setfattr
    inst_hook cmdline 10 "$moddir/memory.sh"
    inst_hook pre-pivot 90 "$moddir/verify.sh"
}

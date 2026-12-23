# halOS from the network

Starts halOS on a machine without installing it. The machine needs a network cable, UEFI and at least 16 GB of memory.

## Start it

1. Start the machine from [netboot.xyz](https://netboot.xyz/downloads), from a USB drive or your network. With Secure Boot on, use its [signed USB image](https://github.com/netbootxyz/netboot.xyz/releases/latest/download/netboot.xyz-sb.img). That image is signed only with Microsoft's 2011 key. If a newer machine refuses it, turn Secure Boot off and use the regular `netboot.xyz.img`.
2. Choose **Utilities (UEFI)**, then **Set custom menu**, and type this address:

   ```
   https://github.com/n4berius/halOS/releases/download/edge
   ```

3. Go back to the main menu and choose **Custom URL Menu**, then **Run halOS without installing it**.

The display then shows the machine's address. Open it in a browser: no password is needed until you choose one, so anyone on your network can use it too.

### From your own netboot.xyz server

A netboot.xyz server on your network, such as the [Proxmox community script](https://community-scripts.org/scripts/netboot-xyz)'s container, can show halOS without anyone typing the address. Add this line to its `boot.cfg` (`/var/www/html/boot.cfg` in that container), below `set site_name`:

```
set custom_url https://github.com/n4berius/halOS/releases/download/edge
```

- Turn Secure Boot off: `netboot.xyz.efi` isn't signed.
- Start the machine with PXE. With UEFI HTTP boot, netboot.xyz loads its public menu and not your server's.
- `PXE-E23` with that container: run `systemctl restart tftpd-hpa` in it once. The script changes the served folder without restarting the service.
- netboot.xyz starts but finds no network: use `netboot.xyz-snponly.efi` as the boot file.

## From a USB drive instead

The USB image of the [latest release](https://github.com/n4berius/halOS/releases/latest) does the same without netboot.xyz, an address to type, or a network while it starts. It also starts with Secure Boot on when a machine trusts only Microsoft's newer 2023 key, which netboot.xyz's signed image doesn't. Write it to a USB drive of 2 GB or more, start the machine from that, and choose **Run halOS without installing it**. The whole system is copied into memory, so the drive can be unplugged once the display shows the address. Leave it in for an install: the halOS image to install is on it too. Without the drive, an install downloads it.

`sudo netboot/build.sh <any address>` makes it too, as `output/netboot/halos-live.img`.

## What is kept

Models, settings and engines are in memory, and a restart loses them. halOS doesn't touch any disk by itself.

- **Keep models and settings on a disk** (5 on the display, or `sudo halos live keep`): a disk that has halOS on it already is used as it is. Any other disk is erased first, after you typed `erase`. halOS then uses that disk at every later network start.
- **Install halOS** (6 on the display, or `sudo halos live install`): on that disk or another one. Installing on the disk you already use keeps its models and settings.

There are no updates in this mode. Every start from the network loads the newest version. A USB drive keeps the version that was written to it.

## Your own server

`sudo netboot/build.sh http://<your server>/halos` writes the files to `output/netboot`. Serve that folder at the address, and use the address in netboot.xyz. In an iPXE script of your own, `chain http://<your server>/halos/custom.ipxe` does the same. Two settings can come before that line:

| Setting | What it does |
|---|---|
| `set halos_pick run` | Starts halOS without showing the menu |
| `set halos_args …` | Adds to the kernel's command line. `systemd.set_credential=halos.admin-password:…` sets the password, which anyone on that network can then read |

## How it works

`build.sh` takes the halOS image as it is. `vmlinuz` is its kernel. `initrd.img` is a small first system that downloads `rootfs.squashfs`, the whole image in one compressed file, checks its hash and starts it with changes going to memory. `shimx64.efi` is Fedora's signed loader for machines with Secure Boot on.

`halos-live.img` has the same kernel, `initrd.img` and Fedora loaders on one partition, and `rootfs.squashfs` on a second one. A third holds the halOS image for installs. `netboot/usb` puts it together.

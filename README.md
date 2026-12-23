# halOS

An operating system that turns an AMD Strix Halo machine into an LLM server, managed from a browser.

**Early work.** The web UI is still being built, and nothing here has been tried on real hardware yet.

## What it does today

- Installs from a USB drive. It asks for a disk and a password for `halos_admin`.
- Encrypts settings and keys. The machine's TPM unlocks them at every start. A recovery key does if the TPM can't.
- Runs engines in locked-down Podman containers without internet access. The first is [Halogen](https://github.com/peonist-ai/halogen-flash-server).
- Downloads only the models you pick, and checks every file.
- Reinstalls without losing models or settings.
- Runs [straight from the network](netboot/README.md) through netboot.xyz, without being installed.
- Shows a small menu on the display: address, network, password reset, restart.

The encryption protects a disk that is removed, sold or returned. It does not protect a stolen machine, which unlocks itself. Anyone at the display can reset the `halos_admin` password.

## Try it

Download `halos-usb-image` from a finished [Image run](https://github.com/n4berius/halOS/actions/workflows/image.yml), write it to a USB drive and start the machine from it. **The disk you choose is erased.**

Until the web UI is there, sign in over SSH as `halos_admin`:

```
sudo halos vault recovery-key                      # keep this somewhere safe
halos model list
sudo halos model pull halogen qwen3.8-27b
sudo halos engine model halogen qwen3.8-27b
sudo halos engine start halogen
sudo halos key                                     # the API key for http://<address>:8731/v1
```

## Engines

Each engine is one file in [`engines/`](engines/): its container, devices, settings and models. A new version of an engine needs a new file, not a new halOS: `sudo halos engine add <file>`.

## In this repository

| Folder | What |
|---|---|
| `crates/halos` | The `halos` program: engines, models, encryption, display menu |
| `engines/` | One file per engine |
| `image/` | The system image, on Fedora bootc |
| `installer/` | The USB installer |
| `netboot/` | Starting from the network, without installing |
| `tests/vm/` | Installs, restarts and reinstalls in a virtual machine |
| `tests/netboot/` | Starts from the network in a virtual machine, and installs from there |

The version is in `Cargo.toml`. The image and installer build on what [halos-flash](https://github.com/n4berius/halos-flash) (MIT) proved.

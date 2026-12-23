# halOS

An operating system that turns an AMD Strix Halo machine into an LLM server, managed from a browser.

**Early work.** Most of it has only been tested in virtual machines. [What has been tested](INSTALL.md#what-has-been-tested) says what ran on a real one.

## What it does today

- Installs from a USB drive, set up in a browser or on the machine's display. You choose the password for `halos_admin` on the first visit to its page.
- Encrypts settings and keys. The machine's TPM unlocks them at every start. A recovery key does if the TPM can't.
- Is managed from a browser: pick a recommended model, download it, start it, chat with it and change its settings.
- Gives apps one address and their own API keys, for each user or for a proxy.
- Runs engines in locked-down Podman containers without internet access. The first is [Halogen](https://github.com/peonist-ai/halogen-flash-server).
- Downloads only the models you pick, and checks every file.
- Reinstalls without losing models or settings.
- Runs [straight from the network](netboot/README.md) through netboot.xyz, or from a USB drive, without being installed.
- Warns about a drive that is failing, full or worn out, and about heat. By email too, if you like.
- Gets a free certificate from Let's Encrypt for HTTPS and renews it, through your DNS provider or over port 80.
- Saves all settings in one file, locked with a password.
- Shows a small menu on the display: address, network, password reset, restart.

The encryption protects a disk that is removed, sold or returned. It does not protect a stolen machine, which unlocks itself. Anyone at the display can reset the `halos_admin` password.

## Try it

[INSTALL.md](INSTALL.md) has the steps, from a USB drive or from the network. With Secure Boot on, use the USB drive. **The drive you choose is erased.**

Open `http://halos.local` in a browser on the same network, or the address that the display shows, and choose the password for `halos_admin`. Do this soon: until then, anyone on your network can. Apps use `http://<address>/v1` with a key from Credentials.

Everything also works over SSH: see `sudo halos help`.

## Engines

Each engine is one file in [`engines/`](engines/): its container, devices, settings and models. A new version of an engine needs a new file, not a new halOS: `sudo halos engine add <file>`.

## In this repository

| Folder | What |
|---|---|
| `crates/halos` | The `halos` program: engines, models, encryption, display menu |
| `crates/halosd` | The service behind the web UI, and the model API for apps |
| `ui/` | The web pages |
| `dev/` | Stand-ins for the engine, Podman and Hugging Face, and tests that use them |
| `engines/` | One file per engine |
| `image/` | The system image, on Fedora bootc |
| `installer/` | The questions of an install, and preparing the disk |
| `netboot/` | The USB drive and the network start |
| `tests/vm/` | Installs, restarts and reinstalls in a virtual machine |
| `tests/netboot/` | Starts from the network in a virtual machine, and installs from there |

The version is in `Cargo.toml`. The image and installer build on what [halos-flash](https://github.com/n4berius/halos-flash) (MIT) proved.

## Working on the web UI

`dev/run.sh` starts the service with stand-ins, so it needs no AMD GPU: build the pages first with `npm ci && npm run build` in `ui/`. `dev/api_test.py --more` and `node dev/e2e.cjs` go through everything. `dev/settings_test.py` sends alerts by email and changes the network address. `dev/https_test.py` gets certificates from Let's Encrypt's own test server.

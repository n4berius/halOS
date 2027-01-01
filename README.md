<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/banner-dark.svg">
    <img src="docs/images/banner-light.svg" alt="halOS: your own LLM server, run from a browser" width="100%">
  </picture>
</p>

<p align="center">
  <a href="https://n4berius.github.io/halOS/">Website</a> ·
  <a href="#features">Features</a> ·
  <a href="docs/ui.md">See the web UI</a> ·
  <a href="#the-halos-family">Apps and Nexus</a> ·
  <a href="INSTALL.md">Install</a> ·
  <a href="https://github.com/n4berius/halOS/releases">Releases</a> ·
  <a href="https://github.com/n4berius/halOS/issues/new">Report an issue</a>
</p>

halOS is an operating system that turns an AMD Strix Halo machine into an LLM server. You manage it from a browser, and you don't need to know Linux.

> [!WARNING]
> **Work in progress.** halOS has been installed on one real machine so far, an AMD Ryzen AI Halo with 128 GB. Halogen runs there and answers in Chat. Most other features have only been tested in virtual machines and with stand-ins. [What has been tested](INSTALL.md#what-has-been-tested) has the list for installing, and [the hardware page](docs/hardware.md) the list of machines.

<a href="docs/ui.md">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/ui/dashboard-dark.webp">
    <img src="docs/images/ui/dashboard-light.webp" alt="The halOS Overview page: the running model, its memory use, alerts, the address for apps, and a chat panel">
  </picture>
</a>

<p align="center"><sub>Sample data. <a href="docs/ui.md">See the other pages</a>.</sub></p>

## Features

**Models and chat**
- Recommends models that fit your machine's memory, and shows how much each one needs.
- Downloads only what you pick, from Hugging Face, and checks every file.
- Shows when a model has a newer version, and updates it when you say so.
- Copies models to and from an SMB or NFS share or a USB drive, and shows which ones each side has.
- Lets you chat with the running model in the browser, also on a phone. It shows how full the context is, and keeps your chats for you alone.

**Engines**
- Runs engines in locked-down Podman containers without internet access. [Halogen](https://github.com/peonist-ai/halogen-flash-server), with its Loom packages, [llama.cpp](https://github.com/ggml-org/llama.cpp), for GGUF files, and, as experiments, [Gufo](https://github.com/gufo-org/gufo), [vLLM](https://github.com/vllm-project/vllm) and [Tessera](https://github.com/kindlingai/tessera).
- Makes and changes pictures beside the chat model, with [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp).
- Uses the GPU, or the GPU with small helper models on the NPU. Without the NPU you can turn the IOMMU off under Settings, which makes the GPU faster.
- Turns engine settings into a form that estimates memory use before you apply a change.

**Apps and people**
- Gives apps one address that speaks the OpenAI and Anthropic APIs, with settings to copy for popular ones.
- Has users and admins, API keys for each user, and service tokens for a proxy.

**Looking after the machine**
- Updates halOS and engines from the browser, now or at a time you pick, and goes back if you don't like the result.
- Charts speed, memory, power and temperature, and exports them to Prometheus.
- Warns about a drive that is failing, full or worn out, and about heat. By email too, if you like.
- Lets the engine sleep when nobody uses it, and wakes it on the next request.
- Measures how fast your model reads and writes.
- Gets a free HTTPS certificate from Let's Encrypt and renews it, through your DNS provider or over port 80.
- Saves all settings in one file, locked with a password. It can go to an SMB or NFS share by itself, every day or week.
- Signs people in with a passkey instead of the password once HTTPS is on, or asks for a code from an authenticator app after the password. Both are optional.
- Shows a small menu on the display: address, network, password reset, restart.
- Takes `halos_admin` through a short tour at the first sign-in, from an empty machine to a first answer. [Help](docs/help/first-steps.md) is built into the pages and works without internet.

**Installing**
- Installs from a USB drive or the network, set up in a browser or on the machine's display. You choose the password for `halos_admin` on the first visit to its page.
- Reinstalls without losing models or settings.
- Runs [straight from the network](netboot/README.md) through netboot.xyz, or from a USB drive, without being installed.
- Encrypts settings and keys. The machine's TPM unlocks them at every start. A recovery key does if the TPM can't.

**Planned, not there yet:** more engines.

The encryption protects a disk that is removed, sold or returned. It does not protect a stolen machine, which unlocks itself. Anyone at the display can reset the `halos_admin` password and remove its passkeys. [SECURITY.md](SECURITY.md) has the other limits, and how to report a problem privately.

## The halOS family

halOS is the server. Two more projects use it:

| [Apps for computer and phone](docs/apps.md) | [halOS Nexus](docs/nexus.md) |
|---|---|
| [<img src="docs/images/apps/chat.webp" alt="A chat in the halOS app on a computer" width="400">](docs/apps.md) | [<img src="docs/images/nexus/overview.webp" alt="Three machines on the page of halOS Nexus" width="400">](docs/nexus.md) |
| Chat, projects and Code Mode. No downloads yet. [Code](https://github.com/n4berius/halOS-desktop) | One page and one address for several machines. At the very start. [Code](https://github.com/n4berius/halOS-nexus) |

## Try it

[INSTALL.md](INSTALL.md) has the steps, from a USB drive or from the network. With Secure Boot on, use the USB drive. **The drive you choose is erased.**

Open `http://halos.local` in a browser on the same network, or the address that the display shows, and choose the password for `halos_admin`. Do this soon: until then, anyone on your network can. Apps use `http://<address>/v1` with a key from Users and keys.

Everything also works over SSH, once you turn it on under Settings, SSH: see `sudo halos help`.

## Engines

Each engine is one file in [`engines/`](engines/): its container, devices, settings and models. A new version of an engine needs a new file, not a new halOS: `sudo halos engine add <file>`.

## In this repository

| Folder | What |
|---|---|
| `crates/halos` | The `halos` program: engines, models, encryption, display menu |
| `crates/halosd` | The service behind the web UI, and the model API for apps |
| `ui/` | The web pages |
| `dev/` | Stand-ins for the engine, Podman and Hugging Face, and tests that use them |
| `docs/` | The help that the pages show (`help/`), the tour of the web UI, its pictures, and the logo |
| `engines/` | One file per engine |
| `site/` | The [website](https://n4berius.github.io/halOS/), built from this README and the docs: `npm ci && npm run build` |
| `image/` | The system image, on Fedora bootc |
| `installer/` | The questions of an install, and preparing the disk |
| `netboot/` | The USB drive and the network start |
| `tests/vm/` | Installs, restarts and reinstalls in a virtual machine |
| `tests/netboot/` | Starts from the network in a virtual machine, and installs from there |

The version is in `Cargo.toml`. The image and installer build on what [halos-flash](https://github.com/n4berius/halos-flash) (MIT) proved.

## Working on the web UI

`dev/run.sh` starts the service with stand-ins, so it needs no AMD GPU: build the pages first with `npm ci && npm run build` in `ui/`. `dev/api_test.py --more` and `node dev/e2e.cjs` go through everything. `dev/settings_test.py` sends alerts by email and changes the network address. `dev/https_test.py` gets certificates from Let's Encrypt's own test server. `node dev/signin_test.cjs` signs in with a passkey and with codes.

`node dev/screenshots.cjs` retakes the pictures in [`docs/ui.md`](docs/ui.md). Run it after a change that shows.

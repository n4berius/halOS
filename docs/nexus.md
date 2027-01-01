# halOS Nexus

One web page for all your halOS machines. You run it yourself, in Docker, Podman or LXC. Apps get one address, and Nexus sends each request to a machine that runs the model. The code is in [halOS-nexus](https://github.com/n4berius/halOS-nexus).

> [!WARNING]
> **At the very start.** Version 0.1.0 is published, and it has only been tried against stand-ins, not on real machines.

![Three machines on one page](images/nexus/overview.webp)

<sub>The pages of Nexus with made-up machines.</sub>

## What it does

- **Connects machines** with an address and a six-digit code. Either side can disconnect. While connected, only `halos_admin` can sign in on a machine, its own API keys are off, and everything goes through Nexus. Nothing on it is deleted.
- **Shows them:** what runs on each, memory, graphics, speed, power and temperature.
- **Manages them:** models, engines and their settings, updates, alerts, logs, the self-test, restart and shut down.
- **Gives apps one address** for chat, completions, embeddings and reranking. Pictures, speech and music are not passed on yet.
- **Has users and keys** of its own, and can take them over from your first machine.

A library of models that Nexus keeps and copies to machines comes in the next version.

## One machine

![The models of one machine](images/nexus/machine.webp)

## One address for apps

![The address and keys for apps](images/nexus/connect.webp)

## On a phone

<img src="images/nexus/phone.webp" alt="The overview on a phone" width="260">

## Install it

Your machines need halOS 0.3.9 or newer.

```
docker run -d --name halos-nexus --restart unless-stopped -p 8740:8740 -v nexus:/data --read-only --cap-drop ALL --security-opt no-new-privileges ghcr.io/n4berius/halos-nexus:latest
docker logs halos-nexus
```

Then open `http://<this computer>:8740` and make the admin account with the setup code from the log. With Podman, use `podman` in place of `docker`. For Portainer and for putting HTTPS in front of it, see [the Nexus README](https://github.com/n4berius/halOS-nexus#install-it). Nexus has no HTTPS of its own, so passwords and keys cross your network unencrypted without it.

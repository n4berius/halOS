# Installing halOS

You need:

- a machine with an AMD Strix Halo processor, UEFI, at least 16 GB of memory and a drive of 100 GB or more
- a network cable to your router
- another computer or a phone with a browser

[Which machines halOS runs on](docs/hardware.md) says what is known about yours. If your machine keeps a lot of memory for graphics, set that to the smallest size in its firmware settings.

**The drive you choose is erased.** The one exception is a drive that has halOS on it already: there you can keep your models and settings.

## Which way?

| | USB drive | Network, through netboot.xyz |
|---|---|---|
| **Secure Boot** | Can stay on | **Has to be off** to start the install |
| **Internet during the install** | Not needed | Needed |
| **You prepare** | A USB drive of 2 GB or more | A netboot.xyz server or USB drive |

If you want Secure Boot on, use the USB drive.

## From a USB drive

1. Download the `.img` file of the [latest release](https://github.com/n4berius/halOS/releases/latest).
2. Write it to a USB drive, for example with [balenaEtcher](https://etcher.balena.io). This erases the USB drive.
3. Start the machine from it and choose **Install halOS on this machine**.
4. Choose where to set it up: in a browser, at the address on the display, or with the machine's own keyboard.
5. Choose the drive and confirm. If a drive is erased from a browser, halOS asks for the four digits on the machine's display. It takes a few minutes. Then restart, and take the USB drive out.

## From the network

1. Turn Secure Boot off in the machine's firmware settings. On an AMD Ryzen AI Halo, F2 opens them during the start.
2. Start [netboot.xyz](https://netboot.xyz) on the machine and choose halOS there. [netboot/README.md](netboot/README.md) has the steps, also for your own netboot.xyz server.
3. Choose **Install halOS on this machine** and go on as with a USB drive, from step 4.

The network start gets its own files, so it can be a version behind the latest release.

## After the install

The first sign-in starts a short tour. The pages have their own help, which you can also read here: [First steps](docs/help/first-steps.md).

1. Open the address from the display in a browser and choose the password for `halos_admin`. It is for the web page and for the machine itself. Do this soon: until then, anyone on your network can.
2. Create a recovery key under **Settings**, **Backup and recovery**, and save it somewhere else. You need it if the machine can't unlock its settings by itself.
3. If you installed from the network, put the machine's own drive before the network in the firmware's start order. Otherwise whoever controls your network decides what the machine starts.
4. If you like, sign in with a passkey or add codes from an authenticator app, under **Settings**, **Sign-in**. Passkeys need HTTPS first. If you lose the phone or the key, choose **Remove the passkeys and authenticator codes** in the menu on the machine's display.

The start menu shows for five seconds. After an update it also has the version before, in case the new one doesn't start.

Between versions there can be security patches, with a number such as 0.0.7.1. They bring Fedora's security fixes and nothing else. On a machine with an older version, a patch brings the newer version too. Turn on **Install security patches by themselves** on the **Updates** page if you don't want to think about them.

## Secure Boot

**The limit is netboot.xyz's, not halOS's.** Its normal files, including the ones that a netboot.xyz server of your own hands out, aren't signed, so a machine with Secure Boot on refuses them. netboot.xyz also has a signed USB image, `netboot.xyz-sb.img`. It is signed only with Microsoft's 2011 key, and newer machines can refuse that too. The AMD Ryzen AI Halo it was tried on did.

halOS itself uses Fedora's loader and kernel, signed with Microsoft's 2011 and 2023 keys. So the USB drive and the installed system both start with Secure Boot on.

**Turning it on after a network install** should work, because the installed system is the same either way. Nobody has tested that switch yet. The automatic unlock of your settings isn't tied to Secure Boot. Some firmware clears the TPM when its security settings change, though, and then halOS asks for the recovery key. Save the key before you change anything.

## What has been tested

| | Virtual machine | AMD Ryzen AI Halo |
|---|---|---|
| Network start with Secure Boot off, and installing from the browser | Yes | Yes |
| USB drive with Secure Boot on: start, install, start of the installed system | Yes | Not yet |
| Installing with the machine's keyboard | Yes | Not yet |
| Turning Secure Boot on after a network install | Not yet | Not yet |

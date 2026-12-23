# What's new

## 0.0.6

- Asks for a four digit code from the machine's display before a browser can install halOS and erase a drive. Trying halOS needs no code.
- Keeps SSH off on new installs until you turn it on, on the System page. Machines that have halOS already keep it on.
- Signs you in with a passkey: your fingerprint, face, PIN or a security key. It needs HTTPS, and takes the place of the password on the web page. If HTTPS is off or the name changes, the password counts again.
- Can ask for a code from an authenticator app after the password. There are eight recovery codes for a lost phone.
- An admin can take both off a user's account, and the menu on the display takes them off halos_admin.
- **Security:** a new password for halos_admin ends the sign-ins that used the old one. Until someone has chosen a password, only the local network can open halOS.
- Uses the whole width of a large screen, with a chat beside every page that you can hide.
- Has a logo, and a button to report an issue.

## 0.0.4

- Installs from a browser: pick the drive there, and restart when it is done.
- Has a place for your Hugging Face token, under Credentials. It is checked when you save it. If a model asks for its terms to be accepted, halOS says where.
- Sends alerts by email through your own mail account, such as Gmail, iCloud Mail or Fastmail.
- Shows and changes the machine's address in the browser. If the new address doesn't work, the old one comes back by itself.
- Goes back to the version before an update, for halOS and for each engine.
- Moves to HTTPS by itself when you open its name. The machine's address stays on http, as a way in if the certificate fails.
- Keeps the last week of its charts over a restart.
- Shows a start menu for five seconds, where you can pick the version before the last update. The machine's own boot list calls it halOS.
- Installs on a drive that still has LVM, RAID or swap of an earlier system on it, which failed with "Device or resource busy".
- Offers only releases as updates. Machines got every tested build before.
- Asks at the start of an install whether to set it up in a browser or on the display.
- Asks for no password on the display. The first visit to the page sets it, and a reinstall that keeps the data keeps it.
- Opens without a password while you only try halOS, until you choose one.
- Fixes installing from the browser and from the display after a network start, which always failed. If an install fails, the page shows why.
- Has one USB drive for both: it installs halOS, or runs it without installing. Neither needs the internet, and both also start on machines whose Secure Boot trusts only Microsoft's 2023 key.
- **Security, in 0.0.1 and 0.0.2:** a Loom model package made to do harm could write files outside its own folder. Downloads now refuse such packages. Update before you download models from makers you don't know.
- **Security:** the engine answers only halOS itself, no longer the whole network. API keys reach only the model API of an engine, and pages of other programs on the same address can't change anything in halOS.

## 0.0.2

- Has HTTPS with a free certificate from Let's Encrypt, which renews by itself: through Cloudflare, Porkbun, Namecheap, Hetzner, DigitalOcean, deSEC or DuckDNS, or over port 80.
- Saves all settings, users and API keys in one file, locked with a password, and restores them.
- Runs from the network through netboot.xyz without being installed, and installs from there.
- When it runs from the network, says so on every page, and can keep models and settings on a drive or install halOS from the browser.

## 0.0.1

The first version.

- Installs from a USB drive, and reinstalls without losing models or settings.
- Has a web UI: recommended models for the machine, downloads, engine settings with a memory estimate, chat, users, API keys and metrics.
- Encrypts settings and keys. The machine unlocks them by itself; a recovery key does if it can't.
- Runs Halogen 0.24.0 on the GPU, with small helper models on the NPU if you pick them.
- Downloads updates first and restarts when you say.
- Creates a recovery key on the System page, and reminds you until you have one.
- Lists community Loom programs and makers for Halogen. Models with refusals removed say so in their name.
- Updates halOS and engines from the browser: read what is new, then restart now or at a time you pick.
- Has performance modes: low power, balanced and performance, where the machine offers them.

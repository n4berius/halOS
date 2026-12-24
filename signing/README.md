# Approving updates

Machines with halOS 0.0.7 or later install only versions that halOS's maker approved. The approval is a signature, made with a key that is never on GitHub. So a stolen GitHub account isn't enough to reach a machine.

## The keys

There are two, made once with [approve.html](approve.html) on the maker's own computer:

- The **main key** is in the maker's password manager. It approves every version.
- The **spare key** is on paper, somewhere else. It takes over if the main key is lost.

Their public halves are in `image/files/usr/share/halos/keys`. An approval by either counts. Never put a secret key into a chat, an issue or this repository.

Save `approve.html` on your computer and use that copy. It works without the internet and can't send anything.

## Approve a version of halOS

1. The **publish** job of the Image run, on its page, says what to approve, such as `[{"halos":"0.0.8","image":"3f…"}]`.
2. Open your copy of `approve.html`, paste that, paste the main key, and press **Approve**.
3. Start the **Release** workflow with the text that begins with `halos-approval:`. It checks the approval before it publishes anything.

Security patches, such as 0.0.7.1, work the same way.

## Approve an engine file

```
signing/approval.py request engine engines/halogen.json       # paste this into approve.html
signing/approval.py engine engines/halogen.json <approval>    # writes engines/halogen.json.sig
```

Commit both files together. Until the approval fits the file, machines don't offer the new version.

## If a key is lost or stolen

**The main key.** Approve with the spare one from now on, since every machine knows it. Make new keys with `approve.html`, and use only one of them, as the new spare: the old spare is now the main key. The next version brings the new list. Machines that skipped some versions still update, because they know the old spare.

If the main key was *stolen*, hurry: until a machine has the version with the new list, it accepts the stolen key.

**The spare key.** The same: the main key stays, and the next version brings a new spare.

**Both.** No machine can update by itself any more. Someone has to run this on each one, over SSH, and it takes the next version without an approval, once:

```
sudo halos update download --unsigned
sudo halos update apply
```

## What is checked where

- **halOS:** `/etc/containers/policy.json` asks for a signature on `ghcr.io/n4berius/halos`, and bootc refuses to download anything else. `halos update` refuses a version that isn't newer. An install from the network checks the image too.
- **Engines:** halosd checks the approval of a newer engine file. The file names the engine's image by its hash.
- **Not checked:** the USB image and the network start files themselves, since nothing on the machine can do it yet.

`tests/netboot/run.sh <image> <logs> update` tries all of it in a virtual machine, with keys of its own. `node signing/test.cjs` tries the page.

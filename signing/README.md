# Approving updates

Machines with halOS 0.0.7 or later install only versions that halOS's maker approved. The approval is a signature by a key. GitHub keeps that key locked away and uses it only after the maker presses **Approve** there, once for each version.

## The keys

There are two, made once with [approve.html](approve.html) on the maker's own computer:

- The **main key** approves every version. It is in the maker's password manager, and a secret on GitHub.
- The **spare key** is on paper and never goes to GitHub. It takes over if the main key is lost or stolen.

Their public halves are in `image/files/usr/share/halos/keys`. An approval by either counts. Never put a secret key into a chat, an issue or a file of this repository.

## Approve a version of halOS

1. Start the **Release** workflow with the number of the Image run.
2. GitHub tells the maker that a review is waiting. The page of the run shows the version, what is new and every change since the last release.
3. The maker presses **Review deployments**, ticks **release**, and presses **Approve and deploy**. Then it is published.

Security patches, such as 0.0.7.1, work the same way. With `practice` in place of the number, the workflow tries the key and publishes nothing.

## Approve an engine file

The **Engines** workflow looks for a newer Halogen every six hours. If there is one, it waits for the same click, and its page shows what is new and every line of the file that differs from the version approved last. After the click, the changed file and its approval, `<file>.sig`, go to main together. Until then nothing changes for any machine.

It stops with an error if Halogen's licence changed or its container starts in another way. Then somebody has to look first, and change `engines/halogen.json` by hand.

Every approved file also stays in `engines/versions/`, and `engines/versions/<id>.list` names the newest five. People can choose any of those on the Engines page. To stop offering one, take its line out of the list.

To offer an older version, put its file at `engines/versions/<id>/<version>.json` on main. It waits for the same click, together with whatever else waits, and its page shows how it differs from the newest.

A file changed by hand on main waits for the click too. Until its approval fits, machines don't offer the new version.

## Approve new network start files

The **Netboot** workflow replaces the files that start halOS from the network, and the USB image beside them, only when it is started by hand with **publish** on. After its test it waits for the same click. For a release it takes the files that the Netboot run after the Image run already tested with that very image, so there is no second test. The page of the run lists their checksums, and only files with those are published. It doesn't use the key: machines can't check these files yet, so the click is what keeps the workflows from publishing other files. Whoever may write to the repository can still change the files of a release by hand.

## Set up GitHub

Once, by the maker, in the repository's **Settings**:

1. **Environments**, **New environment**, with the name `release`.
2. Tick **Required reviewers**, add yourself, and leave **Prevent self-review** off. Untick **Allow administrators to bypass configured protection rules**. Press **Save protection rules**.
3. Under **Deployment branches and tags**, choose **Selected branches and tags**, and add the branch `main`.
4. Under **Environment secrets**, add `HALOS_SIGNING_KEY` with the main key.

The workflows check these rules first and stop if one is missing.

## What this protects against, and what not

- Pull requests, other branches and other workflows can't get the key. Neither can someone who may only write to this repository, unless the maker approves their run. So look at the version and the changes before you approve, and don't approve a run you didn't expect: what it runs is on main, and a changed workflow could keep the key.
- **Someone who takes over the maker's GitHub account can approve too.** So can a program that acts as the maker there with enough rights. Two-factor sign-in matters. If it happens, use the spare key, as below.
- An approval stops versions that the maker didn't approve. It doesn't stop a mistake in one that they did.

## Without GitHub

If GitHub can't be trusted, or for the spare key, use `approve.html`. Save it on your computer and use that copy: it works without the internet and can't send anything.

1. Get the line to approve: the **publish** job of the Image run prints it, such as `[{"halos":"0.0.8","image":"3f…"}]`.
2. Paste it and the key into the page, and press **Approve**.
3. Start the **Release** workflow with the text that begins with `halos-approval:`. It then doesn't use the key on GitHub.

For an engine file:

```
signing/approval.py request engine engines/halogen.json       # paste this into approve.html
signing/approval.py engine engines/halogen.json <approval>    # writes engines/halogen.json.sig
```

## If a key is lost or stolen

**The main key.** Approve with the spare one from now on, since every machine knows it: once with `approve.html`, and later as the new secret on GitHub. Make new keys with `approve.html`, and use only one of them, as the new spare: the old spare is now the main key. The next version brings the new list. Machines that skipped some versions still update, because they know the old spare.

If the main key was *stolen*, delete the secret on GitHub, and hurry: until a machine has the version with the new list, it accepts the stolen key.

**The spare key.** The same: the main key stays, and the next version brings a new spare.

**Both.** No machine can update by itself any more. Someone has to run this on each one, over SSH, and it takes the next version without an approval, once:

```
sudo halos update download --unsigned
sudo halos update apply
```

## What is checked where

- **halOS:** `/etc/containers/policy.json` asks for a signature on `ghcr.io/n4berius/halos`, and bootc refuses to download anything else. `halos update` refuses a version that isn't newer. An install from the network checks the image too.
- **Engines:** halosd checks the approval of a newer engine file, and keeps it beside the file. The file names the engine's image by its hash. A settings backup carries both, and a restore takes an engine file only with an approval that fits it. The engine files inside a release are checked before the release asks for its approval (`signing/engines-approved.sh`): if one has no approval that fits, nothing is published.
- **Not checked:** the USB image and the network start files themselves, since nothing on the machine can do it yet. The workflows replace the public ones only after the maker's approval.
- **The Release workflow** takes the image from what the Image or Patch run wrote down when it published it, and stops if the run's tag names another image by then.
- **Security patches** are built only on an image that the maker approved as the version it fixes, named by its hash. The approval page names that image too.
- **The commit** that built an image is written into it, so the approval covers it. A patch or network start files of a release whose git tag names another commit by then aren't made.
- **The engine page** shows every change since the last approved file, or the whole file. If that is too long to show, no approval is asked for.

`tests/netboot/run.sh <image> <logs> update` tries all of it in a virtual machine, with keys of its own. `node signing/test.cjs` tries the page.

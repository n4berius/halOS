# Contributing

## Commits

Commit messages follow [Conventional Commits 1.0.0](https://www.conventionalcommits.org/en/v1.0.0/):

```
<type>[optional scope][!]: <description>

[why, if the description doesn't say it]

[footers]
```

- **Types:** `feat` for something new, `fix` for a bug, and otherwise `docs`, `test`, `ci`, `build`, `refactor`, `perf`, `style` or `chore`.
- **Scopes**, where one fits: `installer`, `image`, `netboot`, `engines`, `ui`, `halosd`, `cli`.
- **Breaking changes** have a `!` before the colon, or a `BREAKING CHANGE:` footer that says what to do.
- Merge commits too, for example `chore: merge main`.

Example: `fix(installer): erase disks that LVM keeps busy`

Commits from before 23 December 2026 don't follow this. They stay as they are.

## Checks

The **Checks** workflow runs for every pull request and for every change on `main`. It gets no secrets. To run the same on your computer:

```
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
(cd ui && npm ci --ignore-scripts && npm run build && node ../dev/markdown_test.mjs)
dev/api_test.py --more && dev/settings_test.py && dev/shares_test.py && dev/pool_test.py && dev/https_test.py && dev/proxy_test.py
node dev/signin_test.cjs && node dev/e2e.cjs && node dev/tour_test.cjs && node dev/phone_test.cjs && node signing/test.cjs
```

The tests in `dev/` start halOS on stand-ins for the engine, podman and Hugging Face. Run them one at a time, since they use the same engine port. The ones in a browser need [Playwright](https://playwright.dev), and `dev/https_test.py` says at its top how to get Pebble.

A page has to fit a phone. `dev/phone_test.cjs` opens every page and dialog at 360 and 412 pixels, with long names, and fails when something sticks out, lies on top of something else or is squeezed into a narrow column. When you add a page, add it to the list in that file, and give what it shows a long name there. `E2E_SHOTS=DIR` keeps a picture of everything it looked at.

`rust-toolchain.toml` names the Rust that checks the code. It is the one in `RUST_IMAGE` of `versions.env`, which builds the system image. Raise both together.

Once a week the workflow also asks `cargo audit` and `npm audit` whether a package has a known problem.

## Engines

The **Engines** workflow finds new versions of Halogen and llama.cpp by itself (`scripts/engine-news.py`). A new version or a changed file in `engines/` reaches machines only after halOS's maker approves it there. See [signing](signing/README.md).

## Releases

1. Give what is new its lines in `CHANGELOG.md`, under the version in `Cargo.toml`.
2. Run the **Update** workflow with the number of an Image run on `main` that passed. It updates the last release to that build in a virtual machine, and goes back.
3. Run the **Release** workflow with the same number. It waits until halOS's maker presses **Approve** on its page. See [signing](signing/README.md). Installed machines are then offered that build. Other builds on `main` never reach them.
   It releases the image that the Image run wrote down as published. If the run's tag names another image by then, it stops.
   To release a single fix without the rest of `main`, make a branch `claude/release-<version>` from the last tag and start the **Image** workflow on it. The other steps stay the same. Then merge the branch into `main`.
4. Raise the version in `Cargo.toml` with the next change, so that two builds with different content don't share a number.

## Security patches

The **Patch** workflow runs every Wednesday. If Fedora has security fixes for the newest release, it takes that release's image, installs only those fixes, and gives it a fourth number, such as `0.0.7.1`. halOS's own programs stay as they are. The run tests the install, the update and the way back, and publishes nothing.

To publish a patch, run the **Release** workflow with the number of the Patch run. Each patch waits for the owner's approval, like a release. If one waits for longer than a week, the next run builds it again with the newer fixes.

## The network start files

The files that start halOS from the network, and the USB image beside them, are those of the `edge` pre-release. To replace them, start the **Netboot** workflow on `main` with **publish** on. After its test it waits for the maker's approval, like a release.

The system image has a layer for each package, so that machines download only what changed. Image and Update runs print how much that is.

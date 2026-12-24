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

The **Engines** workflow finds new versions of Halogen by itself (`scripts/engine-news.py`). A new version or a changed file in `engines/` reaches machines only after halOS's maker approves it there. See [signing](signing/README.md).

## Releases

1. Give what is new its lines in `CHANGELOG.md`, under the version in `Cargo.toml`.
2. Run the **Update** workflow with the number of an Image run on `main` that passed. It updates the last release to that build in a virtual machine, and goes back.
3. Run the **Release** workflow with the same number. It waits until halOS's maker presses **Approve** on its page. See [signing](signing/README.md). Installed machines are then offered that build. Other builds on `main` never reach them.
   To release a single fix without the rest of `main`, make a branch `claude/release-<version>` from the last tag and start the **Image** workflow on it. The other steps stay the same. Then merge the branch into `main`.
4. Raise the version in `Cargo.toml` with the next change, so that two builds with different content don't share a number.

## Security patches

The **Patch** workflow runs every Wednesday. If Fedora has security fixes for the newest release, it takes that release's image, installs only those fixes, and gives it a fourth number, such as `0.0.7.1`. halOS's own programs stay as they are. The run tests the install, the update and the way back, and publishes nothing.

To publish a patch, run the **Release** workflow with the number of the Patch run. Each patch waits for the owner's approval, like a release. If one waits for longer than a week, the next run builds it again with the newer fixes.

The system image has a layer for each package, so that machines download only what changed. Image and Update runs print how much that is.

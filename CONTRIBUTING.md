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

A newer file in `engines/` reaches machines only with an approval beside it, named `<file>.sig`. See [signing](signing/README.md).

## Releases

1. Give what is new its lines in `CHANGELOG.md`, under the version in `Cargo.toml`.
2. Run the **Update** workflow with the number of an Image run on `main` that passed. It updates the last release to that build in a virtual machine, and goes back.
3. Approve the build: its **publish** job says what to paste into `signing/approve.html`. Only halOS's maker has the key. See [signing](signing/README.md).
4. Run the **Release** workflow with the same number and the approval. Installed machines are then offered that build. Other builds on `main` never reach them.
   To release a single fix without the rest of `main`, make a branch `claude/release-<version>` from the last tag and start the **Image** workflow on it. The other steps stay the same. Then merge the branch into `main`.
5. Raise the version in `Cargo.toml` with the next change, so that two builds with different content don't share a number.

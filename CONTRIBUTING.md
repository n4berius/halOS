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

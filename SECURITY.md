# Security

## Report a problem

**[Report it privately on GitHub](https://github.com/n4berius/halOS/security/advisories/new).** Please don't open a public issue for it, so that nobody can use the problem before there is a fix.

Say what someone could do, how to repeat it, and which version of halOS you have. The **System** page shows the version. Leave out passwords, API keys and recovery keys.

If the problem is in an engine or a model, not in how halOS runs it, report it to its makers.

## Which versions get fixes

Only the latest [release](https://github.com/n4berius/halOS/releases). Fixes come as a new release, which halOS offers under **System**. [What's new](CHANGELOG.md) marks them with **Security**.

## What halOS doesn't protect against

These are known, so they need no report:

- **A stolen machine.** It unlocks its settings by itself. The encryption protects a drive that is removed, sold or returned.
- **Someone at the machine's display.** They can reset the `halos_admin` password there.
- **Someone on your network before the first password.** Until you choose one, anyone there can. The same goes for a halOS that you only try, without installing it.
- **Your network, while HTTPS is off.** Others on it could read what you type and the answers.
- **A network start that someone else controls.** Whoever controls your network decides what a machine starts from it. After the install, put the machine's own drive first.

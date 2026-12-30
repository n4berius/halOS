# Backups and the recovery key

Both are under **Settings**, **Backup and recovery**.

## Recovery key

halOS encrypts your settings and keys. The machine unlocks them by itself at each start, with its security chip (TPM). The **recovery key** unlocks them when it can't: after moving the drive to another machine, or if the chip was reset.

Create it, and keep it away from this machine, for example in a password manager or on paper. It is shown only once. Without it, those settings can be lost for good.

A stolen machine still unlocks itself. The encryption protects a drive that is removed, sold or returned.

## Settings backup

One file with your settings, users, API keys and list of models, locked with a password you choose. Models, chats and projects are not in it. halOS can't recover that password.

**Automatic backups** send the same file to a NAS or another computer, every day or every week.

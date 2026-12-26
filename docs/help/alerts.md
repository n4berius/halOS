# Alerts on your phone and elsewhere

halOS shows alerts on its pages. It can also send them to you. An admin sets this up under **Settings**, **Where alerts go**.

## Your phone

It works through ntfy, a free app for Android and iPhone that needs no account.

1. Press **Set up**.
2. Install the ntfy app. The page has links to it.
3. On Android, scan the code, or press **open it in ntfy** if you read the page on the phone. On an iPhone, press **+** in the app and enter the topic the page shows.
4. Press **Send a test**.

Keep the topic to yourself. Whoever knows it can read your alerts and send their own.

**Official or local.** **Official** sends through ntfy.sh, on the internet. **Local only** sends through your own ntfy server: type its address. It must take messages without a sign-in. An iPhone only gets them at once if your server has `upstream-base-url` set, which tells ntfy.sh that there is a message, not what it says.

## Email

halOS sends through your own mail account, such as Gmail or iCloud Mail. It sends a test before it saves.

## Webhook

For Discord, Slack, home automation and the like. halOS posts JSON to the address you give. `alerts` lists each one with `title` and `level`. `text` and `content` hold the same as plain text, for chat services. halOS doesn't show the address again, since it can hold a secret.

## What is sent

For the phone and the webhook you choose: updates, drives, requests for more tokens, and everything else. Only a short headline goes: never who asks for more, which model has a newer version, or anything from a chat. The phone also gets this machine's address, so that a tap opens halOS. Email has the whole alert.

Nothing can be approved from a phone, an email or a webhook. Answer on the halOS page.

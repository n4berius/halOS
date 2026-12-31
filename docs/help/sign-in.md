# Signing in safely

Change your password under **Settings**, **Your password**. Users find it under **My access**.

## What the sign-in page shows

Beside the form it shows the machine's name, the running model, its speed, and how many requests are in progress or waiting. The more parameters the model has, the larger the core of light. While Folding@home works, a protein folds there instead, and the page says so. It never shows who asks, or what.

At first only visitors on your own network see more than the name. An admin can change that under **Settings**, **Sign-in**: your network, everyone who can open the page, or nobody.

## Passkeys

A passkey signs you in with your fingerprint, face, PIN or a security key. Once you have one, the web page no longer takes your password. Passkeys need HTTPS, which halOS or a reverse proxy in front of it provides. Add a second one on another device, so that a lost phone doesn't keep you out. Once halos_admin has a passkey, only halos_admin can change or turn off HTTPS.

## Codes from an app

An authenticator app gives a new code every half minute. halOS can ask for it after your password. Keep the recovery codes it shows you.

## SSH

SSH is a command line from another computer, for people who know Linux. It is off until you turn it on. You never need it.

## If you are locked out

- **A user**: an admin sets a new password or resets the sign-in under **Users and keys**.
- **halos_admin**: plug a screen and keyboard into the machine. The menu there sets a new password and removes passkeys and codes.

So anyone who can touch the machine can take over `halos_admin`. Put it where you trust the people.

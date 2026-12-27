# The halOS web UI

A tour of the pages. These are the real pages with sample data: the names, keys, speeds and charts are made up. halOS is a work in progress, so pages still change.

[Back to the README](../README.md)

## Overview

What runs, how much memory it takes, what needs your attention, and the address for your apps. The menu on the left holds every page, and the search button or Ctrl K finds a page or a setting. On a wide screen, the chat stays open beside the server's pages.

![The Overview page](images/ui/dashboard-light.webp)

## Models

Models picked for your machine, best match first. Each bar shows how the memory would be used, so you know that a model fits before you download it.

![The Models page](images/ui/models.webp)

## Downloads

Pause, resume or stop a download. If one fails, the page says why.

![The Downloads page](images/ui/downloads.webp)

## Engine settings

Every setting explained, with the name of its variable below. The memory estimate at the top follows your changes. The engine can also sleep when nobody uses it, and wake on the next request.

![The Engine settings page](images/ui/engine.webp)

## Chat

Talk to the running model. What you write stays on the machine, encrypted, and only you can open it again. The line under the message box shows how full the model's context is and how fast it writes. Select it for the tokens in and out. Your past chats are listed on the left.

![The Chat page](images/ui/chat.webp)

## Users and keys

Users, a key for each app, service tokens for a proxy, and your Hugging Face token.

![The Users and keys page](images/ui/keys.webp)

## Connect an app

Settings to copy for popular chat and coding apps, with this machine's address, the running model and your key filled in.

![The Connect an app page](images/ui/connect.webp)

## Reporting

Speed, waiting requests, memory and temperatures from live to the last 30 days, and a speed test. Prometheus can read them too.

![The Reporting page](images/ui/reporting.webp)

## Settings

One window for the machine itself: its hardware, updates and power, the network and HTTPS, signing in, backups and alerts. A search box finds a setting.

![The Settings window](images/ui/system.webp)

## Help

Every page has a Help link, and the help works without internet. It holds the same texts as [docs/help](help/first-steps.md). At the first sign-in, `halos_admin` gets a short tour of the pages.

## Dark theme

Under **Settings**, **Appearance**, you choose a light or a dark theme. Until you do, halOS follows your system.

![The Overview page in the dark theme](images/ui/dashboard-dark.webp)

## On a phone

Every page also fits a small screen. In Chat, the message box stays above the keyboard.

<img src="images/ui/phone.webp" alt="The Overview page on a phone" width="320"> <img src="images/ui/phone-chat.webp" alt="The Chat page on a phone" width="320">

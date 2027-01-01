# Folding@home

[Folding@home](https://foldingathome.org) is a research project that studies diseases such as cancer and Alzheimer's on computers that volunteers lend it. halOS can lend it your machine's graphics chip while nobody is using it. It is off until you turn it on, and only admins can.

## Turn it on

1. Open **Settings**, then **Folding@home**.
2. Read what it costs.
3. Press **Turn on Folding@home**. halOS downloads the program, and it starts once the machine has been quiet for the time you chose.

Your name, team number and passkey are optional. With them, Folding@home counts the work as yours. You don't need a Folding@home account.

## Your Folding@home account

If you have an account at Folding@home, you can have this machine show up among your machines on [their site](https://app.foldingathome.org).

1. On their site, sign in and copy your **account token**.
2. In halOS, with Folding@home turned on, paste it under **Your Folding@home account** and press **Link**. It links the next time it folds.
3. halOS keeps the token only until it is linked. Folding@home's program keeps a copy in its own folder, which **Uninstall** removes.
4. Afterwards you can make a new token on their site. This machine stays linked. Anyone who has a token can add machines to your account, so don't share it.

Linking doesn't choose who gets the points: put your name (and passkey, if you have one) under **Settings** on the same page.

halOS stays in charge. Folding still gives way to your own work. While it folds, their site can pause it, finish it, change its settings or throw away its current work; halOS puts its own settings back within seconds. To unlink, remove the machine on their site.

## How fast it computes

Folding@home can reach the graphics chip in two ways: **HIP**, which is meant to be faster, and **OpenCL**. halOS tries HIP on your graphics each time Folding@home starts, and uses OpenCL if HIP doesn't work. A piece of work started with OpenCL finishes with it. If a piece of work fails while using HIP, halOS stays with OpenCL until a newer halOS brings a changed HIP.

To see which one is used, open **System** → **Logs**, pick Folding@home, turn on **Debug** and look for `Configuring platform HIP` or `Configuring platform OpenCL`. A downloaded report says it too.

If Folding@home couldn't be downloaded, such as right after a restart before the network is there, halOS tries again by itself.

## If it keeps failing

If piece after piece of work fails, halOS stops folding and says so on the page, so that no more work is wasted. Press **Try again** to start it again.

While it folds, a protein turns on new chats and on the sign-in page, and admins see how far it is at the bottom of the menu. The sign-in page shows it only to those who may see its activity there (**Settings**, **Sign-in**).

## Chat and apps come first

Folding stops as soon as someone sends a request, and the request doesn't wait for it. Loading a model waits a few seconds until folding has given back its memory. Work that is half done is kept and goes on later.

[Agent World](agent-world.md) doesn’t count as someone using the machine: folding goes on while the character takes a turn, and both go a bit slower. A piece of work that isn't finished by Folding@home's deadline is wasted, so a machine that is busy most of the day may not finish much.

## What it costs

A folding chip uses much more power than a resting one: expect about 100 watts more, and louder fans. The page shows what the chip used this month, and what that costs if you have set your price of electricity under **Reporting** → **Costs**.

With **Sleep when idle** on, the model's memory is still freed, but the machine no longer saves power while it folds.

To stop for a while, press **Pause until tomorrow**.

## Outside software

Folding@home is not part of halOS, and its programs come from Folding@home, not from halOS. halOS downloads its program when you turn it on, and that program then downloads the science programs from Folding@home and runs them. They run in a box of their own: they can't read halOS's settings, passwords, chats or models. They reach the internet, but not the private addresses of your network, such as ones that start with 192.168 or 10, this machine’s own among them. A network that uses public addresses inside, or IPv6, may not be covered.

To remove everything of it, turn it off, then press **Uninstall**.

# Updates

Open **Settings**, **Updates**. Nothing installs by itself unless you say so.

## New versions

**What's new** says what changed. **Update** downloads it, then restarts now or at a time you pick. The version you had stays on the drive, and **Go back** returns to it. Only halos_admin can go back to an earlier halOS, because that also brings back the halos_admin password from before the update.

The start menu of the machine shows for five seconds. After an update it also offers the version before, in case the new one doesn't start.

halOS installs only versions that its maker approved.

## The check after an update

When you update the engine or the model that is running, halOS first tests how fast it is and asks it eight easy questions. After the switch it does the same again. Each test takes a minute or two, and the second waits until nobody is using the model.

**Overview** shows the result. If the model is clearly slower, or gets fewer questions right, **Go back** returns to the version before and **Keep the update** closes the note. halOS never goes back by itself for this. An update that doesn't start at all is different: then halOS goes back by itself where it can.

If the model wasn't running before the update, or somebody was using it, halOS has nothing to compare with, and says so. The same if you changed its settings in between. The update goes ahead either way.

## Security patches

Between versions there can be a patch, with a number such as 0.0.7.1. It brings security fixes from Fedora, the Linux halOS is built on, and nothing else. On a machine with an older version, a patch brings the newer version too. Turn on **Install security patches by themselves** if you don't want to think about them.

## Engines and models

Engines update on the same page. halOS keeps two versions of an engine on the system drive: the one in use and the one before. It removes older ones, and downloads one again if you choose it. Models update under **Models**, **My models**.

# Models

A model is the file that writes the answers. Larger ones are usually better and slower, and they need more memory. halOS downloads only what you pick, and checks every file.

## Pick one

**Recommended** lists models that suit your machine. The coloured bar shows how the memory would be used:

- **Fits**: it runs with room to spare.
- **Tight**: it runs, with little room left.
- **Too big**: it doesn't run on this machine as set up.

**Find models** searches Hugging Face, a large public collection of models. You can also paste the address of a model's page. Some makers ask you to accept their terms first, with a token you add under **Credentials**, **Hugging Face**.

A model marked **Refusals removed** was changed so that it no longer turns requests down. It can write harmful, illegal or false things. halOS asks an admin to accept that before the model is used. After that, a red warning sign before the model's name takes the place of the banner. Point at it, or tap it, to see when it was accepted.

## Downloads

**Downloads** shows the progress. You can pause, resume or stop one. A download goes on when you close the page.

## Download from

At the bottom of **Find models** you choose where downloads come from: Hugging Face, which is the usual choice, Pirate Face or OpenFace. The last two hand out torrents: the file comes from other people who have it, or from a web address the torrent names, often Hugging Face itself.

- Only models with an open licence that are still public are taken from them.
- halOS keeps a file only if it is exactly the one it expected.
- Not every model is there. If a download says so, set **Download from** back to Hugging Face.
- Others who share the same torrent can see your internet address. halOS sends them next to nothing and stops once the model is here.

**VPN.** You can add the WireGuard file that your VPN provider gives you. Then everything halOS asks of Pirate Face or OpenFace, and the download itself, goes through the VPN, and stops if the VPN does. Nothing else on the machine uses it.

## Models you have

**Installed** lists them by what they do: chat, music and sound effects, and NPU helpers. Versions of one model stand together under its name. Tags show the engine that runs a model and what it can do.

Select a model to open it. There you can delete it to make room on the drive, or update it when it has a newer version, and go back afterwards. If the engine can’t start with the newer version of a model you added, halOS goes back to the one before by itself and tells you under the bell.

With four or more models, you can search by name or maker, use **Filter** to show only some, such as those that read images, and choose **Largest** to see what takes the most room.

## Copy models to and from another computer

**SMB/NFS/USB** shows the models on this machine beside those on a NAS or another computer on your network. Connect the shared folder once. It is **read only** until you choose **Copy models both ways** for it.

Each model says whether the other side has it: a green check mark for yes, a red cross for no, and a yellow triangle while it is being copied. Pick models and press **>>** to copy them to the share, or **<<** to copy them to this machine. On a phone the two sides stand one above the other. halOS checks that it may write there and that there is room, then asks you to confirm. Nothing is ever deleted on either side.

Models that halOS copies to a share go into a folder named **halos-models**. When one comes back, halOS checks every file against where it came from, so it keeps its name and its updates. Music and sound effect models that halOS builds on the machine can't be copied to a share.

A **USB drive** shows up on the same page as soon as you plug it in, and needs no setting up. halOS reads drives formatted as exFAT, NTFS, ext4 or FAT32, and never formats one. FAT32 can't hold a file over 4 GB, so use exFAT for large models. Press **Safely remove** before you unplug. A USB drive is only for copying: models don't run from it.

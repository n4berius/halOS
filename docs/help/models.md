# Models

A model is the file that writes the answers. Larger ones are usually better and slower, and they need more memory. halOS downloads only what you pick, and checks every file.

## Get models

**Get models** lists what you can download, grouped by the engine that runs it. Each engine shows a few first: the models halOS recommends for your machine, then the ones people download most. **Show all** shows the rest. Models you already have are not offered again.

**Group by** **Model** puts every version of a model in one row, whoever made it and whichever engine runs it.

Each row says how many parameters the model has, how large the download is, and whether it suits your machine:

- **Fits**: it runs with room to spare.
- **Tight**: it runs, with little room left.
- **Too big**: it doesn't run on this machine as set up.

Open a recommended model's row to see how the memory would be used.

Narrow the list with the buttons for what a model does, and with the filters for engine, parameters, download size, maker and refusals removed. On a phone the filters are behind **Filters**. **Only what fits this machine** is on until you turn it off.

Type a name and press **Search** to look through Hugging Face, a large public collection of models. You can also paste the address of a model's page. Some makers ask you to accept their terms first, with a token you add under **Users and keys**, **Hugging Face**.

halOS hasn't tested what community makers publish. Sizes marked “about” are estimates, and a dash means halOS can't tell.

A model marked **Refusals removed** was changed so that it no longer turns requests down. It can write harmful, illegal or false things. halOS asks an admin to accept that before the model is used. After that, a red warning sign before the model's name takes the place of the banner. Point at it, or tap it, to see when it was accepted.

If your version of llama.cpp can’t load a type of model yet, halOS says so: with a repository’s versions, on a share, and under **My models**. The note goes away by itself once an engine version that knows the type is installed. A new type can take llama.cpp a while.

## Downloads

What is downloading shows at the top of **Models**, where you can pause or resume it. **See downloads** shows every download and can stop one. A download goes on when you close the page.

## Download from

At the bottom of **Get models** you choose where downloads come from: Hugging Face, which is the usual choice, Pirate Face or OpenFace. The last two hand out torrents: the file comes from other people who have it, or from a web address the torrent names, often Hugging Face itself.

- Only models with an open licence that are still public are taken from them.
- halOS keeps a file only if it is exactly the one it expected.
- Not every model is there. If a download says so, set **Download from** back to Hugging Face.
- Others who share the same torrent can see your internet address. halOS sends them next to nothing and stops once the model is here.

**VPN.** You can add the WireGuard file that your VPN provider gives you. Then everything halOS asks of Pirate Face or OpenFace, and the download itself, goes through the VPN, and stops if the VPN does. Nothing else on the machine uses it.

## My models

**My models** lists what is on this machine, grouped by engine, or by what they do when you group by **Model**. Versions of one model stand together under its name. Tags show the engine that runs a model and what it can do. NPU helpers have their own part.

Select a model to open it. There you can delete it to make room on the drive, or update it when it has a newer version, and go back afterwards. If the engine can’t start with the newer version of a model you added, halOS goes back to the one before by itself and tells you under the bell.

With four or more models, you can search and filter them as under **Get models**, and choose **Largest** to see what takes the most room.

## Adapters

An adapter (LoRA) is a small add-on that changes how a model answers. Open a model under **My models** to see its adapters. A Halogen or llama.cpp model that can't take one says why. Halogen takes them for Qwen3.8-27B and for many Loom packages; llama.cpp for its own models.

On a Loom package, adapters work while the model runs on Halogen, not on the Loom engine. Some packages take none: their maker built them another way, or they bring adapters of their own, which apps find in the list of models. A few accept the switch but Halogen still can't load the adapter; halOS then says so beside it.

**Add an adapter** searches Hugging Face for adapters made for that model, takes the address of one, or copies one from a shared folder or a USB drive. halOS checks that it fits before it downloads or copies it. Many adapters on Hugging Face don't fit, and halOS says why.

Turn one on with its switch. An app then gets it by asking for the model's name, a colon and the adapter's name. An app that asks for the model alone gets the model as it was. Turning one on or off restarts the engine if it is running that model. With llama.cpp you can also choose how strong it is.

## Copy models to and from another computer

**Copy to or from a share or USB drive**, under **My models**, shows the models on this machine beside those on a NAS or another computer on your network. Connect the shared folder once. It is **read only** until you choose **Copy models both ways** for it.

Each model says whether the other side has it: a green check mark for yes, a red cross for no, and a yellow triangle while it is being copied. Pick models and press **>>** to copy them to the share, or **<<** to copy them to this machine. On a phone the two sides stand one above the other. halOS checks that it may write there and that there is room, then asks you to confirm. Nothing is ever deleted on either side.

Models that halOS copies to a share go into a folder named **halos-models**. When one comes back, halOS checks every file against where it came from, so it keeps its name and its updates. Music and sound effect models that halOS builds on the machine can't be copied to a share.

A **USB drive** shows up on the same page as soon as you plug it in, and needs no setting up. halOS reads drives formatted as exFAT, NTFS, ext4 or FAT32, and never formats one. FAT32 can't hold a file over 4 GB, so use exFAT for large models. Press **Safely remove** before you unplug. A USB drive is only for copying: models don't run from it.

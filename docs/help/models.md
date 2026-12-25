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

## Models you have

**On this machine** lists them by what they do: chat, music and sound effects, and NPU helpers. Versions of one model stand together under its name. Choose **Largest** to see what takes the most room on the drive, and delete what you no longer use. When a model has a newer version, you can update it, and go back afterwards. If the engine can’t start with the newer version of a model you added, halOS goes back to the one before by itself and tells you under the bell.

## Copy models from another computer

**From a share** copies models from a NAS or another computer on your network, over SMB or NFS. halOS only reads from it.

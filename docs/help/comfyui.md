# ComfyUI

With ComfyUI you build your own steps for making pictures, video and sound, or load a workflow you already have. It has its own screen, which opens in a new tab. Only admins can use it.

ComfyUI is **experimental**: it is new in halOS, and may not work on your machine yet.

## Set it up

1. Open **Chat**, then **ComfyUI**.
2. Read the warning about custom nodes, then press **Download ComfyUI**. The download is about 3 GB and takes about 9 GB on the drive, plus the models you add. halOS has to be installed, with a password.
3. Press **Start**, wait until **Open ComfyUI** shows, and open it.
4. Add the models your workflow needs. When ComfyUI says a model is missing, press its **Download** button: the model is saved on halOS, and a small box shows how far it is. It fetches from Hugging Face and Civitai; models that need a sign-in there can't be fetched yet. Models are kept on the models' drive, apart from the models halOS's other pages use.

## Custom nodes

Custom nodes add new steps to ComfyUI. Add them inside ComfyUI, in its **Manager**. Only ones from the Manager's list can be added that way, not ones from a web address.

**They are programs written by strangers.** ComfyUI runs in a box of its own, so they can't read halOS's settings, passwords, chats or other models. But a bad one can take or change everything in ComfyUI, reach the internet and your local network, and use up this machine. Only add ones you trust.

If one breaks ComfyUI, press **Stop**, then **Start without them**, or **Remove** it. Starting without them is a way back into ComfyUI, not a protection against a bad node: what it left behind can still run.

## Memory

ComfyUI shares the graphics memory with your chat model. For video, turn on **Stop the chat model while ComfyUI runs**: chat then waits until you press **Stop**. Video is slow on this kind of machine: a few seconds of video can take many minutes.

## What you make

Pictures, sounds and videos that ComfyUI saves are also copied to **Artifacts**, for the admin who started it. Workflows stay in ComfyUI.

## Good to know

- ComfyUI opens on port 8188 of the same address. A reverse proxy in front of halOS doesn't pass that port on by itself.
- Its paid online steps (partner nodes) are turned off.
- After some updates of halOS, **Start** first downloads a newer ComfyUI. Press **Start** again when it is done.
- **Stop** gives the memory back. It doesn't start by itself after a restart of the machine.
- **Uninstall ComfyUI** frees the program's space. Your workflows, nodes and models stay.

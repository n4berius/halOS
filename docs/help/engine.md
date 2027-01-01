# Engine settings

The engine is the program that runs a model. **Engines** lists them by what they make.

For **chat**, halOS has **Halogen**, and **llama.cpp** for GGUF files, which most models on Hugging Face come as. Using a model switches to its engine. A second model can stay loaded beside it. llama.cpp has not yet been tried on real hardware.

An engine marked **Experimental** is new and not proven on this hardware. It may fail to start or answer wrongly. It is listed last, its models are never suggested, and nothing of it is downloaded until you choose one. There are four so far, each with its own models under **Models**: [Gufo](https://github.com/gufo-org/gufo), [Tessera](https://github.com/kindlingai/tessera), [vLLM](https://github.com/vllm-project/vllm) and **Loom**, AMD's own server for Loom programs. Gufo is written for AMD Ryzen AI chips and runs a few chosen models; its makers measured it as quick on this kind of machine, which halOS has not checked. Apps have to send the model's own name to it too. Tessera's first start builds code for your GPU and can take five minutes or more. halOS keeps it, so later starts are quicker. Apps have to send the model's own name to Tessera, as **Connect an app** shows it. **Overview** shows less about them than about the others, and halOS doesn't update them by itself.

**vLLM** is made for answering many people or apps at once. It runs models as their makers publish them, so they are larger than the same models on the other engines and need more memory. It is a large download of about 9 GB, takes more than 20 GB of the system drive, and its first start takes several minutes. It sets the **Memory for conversations** aside when it starts. Apps have to send the model's own name, as **Connect an app** shows it. halOS doesn't update it by itself. Start with the small Qwen3 0.6B to see whether it runs on your machine. It has not yet been tried on real hardware.

Loom is new in halOS and has had little testing on real hardware. It builds the model's program at each start, which takes a while. Apps can use its OpenAI compatible chat API, not the Anthropic one. A Loom model, from the community or AMD, runs on Halogen or on Loom from the same download, so it is listed once. Halogen is offered first. Music and sound programs don't count: they aren't shared between the two. Start with the small Qwen3 0.6B to see whether it runs on your machine.

Many Loom packages carry several **presets**: setups their maker made ready, such as one for longer conversations or one for another graphics card. halOS picks the recommended one by itself. To try another on Halogen, choose it under **Preset** on the engine's **Loom** tab. If a package still won't start, choose another model, or go back to the one that ran before.

For **music and sound effects**, it has **audio.cpp**. It runs beside your chat model, starts by itself when a sound is asked for, and has no settings. See the article on music and sound effects. **Pictures** are made the same way, by **stable-diffusion.cpp**.

Each engine has a link to its own issues on GitHub, for problems with the engine itself. The **Loom** tab links to textiles, where the packages come from. Report problems with halOS with **Report an issue**.

**Check for updates** on the Engines page looks for newer versions, and **Update** asks whether to restart now or later. **Choose version** runs another version that halOS's maker has approved, an older one too. It stays until you choose another. audio.cpp is updated with halOS.

## Install and uninstall

You don't need every engine on your machine. halOS comes with none of them: each is downloaded to the system drive the first time you use it, or when you choose **Install**. The Engines page shows which are installed and what each takes.

**Uninstall** takes an engine off the system drive, with every version of it, and says how much that frees. Its models and settings stay. The dialog names any models that no other installed engine can run: they stay on the drive, unused. Stop an engine before you uninstall it: the button stays while it runs or starts, and says so. The programs that **Benchmarks** uses can be uninstalled too, and the next benchmark downloads them again.

An uninstalled engine stays away. The self-test, switching models on request, apps and restoring a backup don't bring it back. It comes back when you choose **Install**, start it or one of its models, choose a version of it, or download a model for it (for music, speech and pictures).

## Settings

Open **Engines** and choose **Settings**.

You don't need to change anything: halOS uses recommended settings for each new model. **Every model keeps its own settings.** Switch to another model and back, and it is as you left it. The memory bar at the top follows your changes, before you apply them. **Make it fit** lowers what is too much.

Changes count when you choose **Restart and apply**. Answers being written then stop.

llama.cpp has **Guessing ahead**, under **Speed**: the next words are guessed first and then only checked, which is quicker than working out each one. **Helper** uses a small extra model that some recommended models have; without one, don't pick a helper choice, or the model won't start. **Copy repeated text** needs none and works with any model. It helps when a reply repeats what is already in the chat, such as an edited file, and does little for ordinary talk.

## Setups

A setup is a set of settings you can choose with one click, under **Setups** on the settings page.

- **Recommended** is halOS's own choice for this model on this machine.
- **Last working** is what the model last started and answered with. halOS keeps it by itself.
- **Save these settings** keeps what is on the page under a name of your choice, for this model. You can keep 20 for each model, and delete them again.
- **Ready-made** setups are for different ways of using a model, such as many requests at once or one very long conversation. Each says where it comes from: the engine's makers, the model's maker, a user, or a suggestion by halOS that nobody has measured. It also says whether it fits your machine.

**Use this** only fills in the settings. Nothing happens until you choose **Restart and apply**, and you can change every value first. Adapters are turned on and off on their own page and aren't part of a saved setup.

**Share yours** turns your settings into a short text to copy or to post on GitHub. **Paste a setup** reads such a text, or lines such as `HALOGEN_KV_SLOTS=8` from a model card. Only settings halOS knows are taken, never folders, names or other variables, and you see what will change first.

## Tune for me

On the **Settings** tab, **Tune for me** tries a few speed settings of the running model on this machine and keeps the fastest that fits. The model restarts for each try and can't answer until it is done. The card says about how long that takes.

It only changes settings that decide speed. How long a conversation can be and the quality of answers stay as they are. **Stop and keep my settings** ends it at any time. Afterward, **Go back to my settings** undoes it, and your old settings are also under **Setups** as "Before tuning".

The button shows for models on llama.cpp and Halogen. Halogen usually starts with its fastest settings already, so there may be nothing to gain.

## GPU and NPU

The **GPU** is the graphics part of the processor, and it runs the main model. The **NPU** is a second, low-power part for small helper models, such as turning speech into text. They are listed by what they do. Where Halogen runs only one model of a kind, turning one on turns the other off.

The NPU needs the **IOMMU**. It can be turned off for the whole machine under **Settings**, **GPU and NPU**, which makes the GPU read long prompts a little faster and protects the machine less. The page says what you give up before you choose. It takes a restart. If the NPU can't be used, halOS says why. A machine that has the IOMMU turned off in its firmware (BIOS) settings has to have it turned on there: halOS can't do that for you.

## Switch models on request

Normally the model you chose answers every request, whatever name an app sends. Turn on **Switch models on request** on the Engines page, and an app that names another model on this machine gets that one: halOS loads it, on the engine it needs. The list of models at `/v1/models` then shows everything that can be asked for, so apps such as Open WebUI offer them all. It is off until you turn it on.

Loading takes from seconds to minutes. The request waits for it, and a streamed answer says meanwhile that it is still coming. Some apps give up on a request that isn't streamed; try again a little later. Answers that are being written are finished first.

Only one model is loaded at a time. While somebody else uses it, it keeps its place until they pause for a minute, or at most for the time you set, so two people can't make the machine swap without end. An app that uses a second, small model for side jobs makes the machine swap for each of them: point both at the same model.

A request never downloads anything. You choose which models can be loaded this way, and whether everybody or only admins can cause a switch. A model with removed refusals needs its warning accepted first. If a model doesn't start, halOS tries it once the way it last worked, and else goes back to the one before. A request changes no versions of models or engines and no adapters. A model is loaded with its own settings, but never with ones that didn't start: then it gets the ones it last worked with, or the recommended ones. A stopped engine stays stopped, no model is switched while a benchmark or test runs, and small models on the NPU go away while another engine runs.

## A second model

Under **Second model** on the Engines page you can keep one more model loaded beside your chat model. Apps then use either by its name, with no waiting. A request that names the second model goes to it. Every other request still goes to the first.

It can be another chat model, or a Halogen community package that [speaks or writes down recordings](speech.md) or [makes music and sound effects](sounds.md). It holds one model at a time. The pages under **Chat** use it while chat goes on.

Both share the machine's memory, so halOS checks that there is room. A large first model leaves little: then only a small second model fits, or none. A second chat model keeps short conversations, two at a time, and you choose how long they may be. For a voice or sound model halOS guesses the memory from the size of its files. Settings, adapters and helpers on the NPU belong to the first model only.

The first model comes first. halOS stops the second one while the first starts, and starts it again afterwards. It doesn't run while the first one is stopped, or during a speed test, **Tune for me**, a benchmark or the self-test. If the memory runs out, the second one is ended before the first.

Its answers count like any other: in each person's and key's use, against their limits, and under **Costs**.

**Sleep when idle** puts only the first model to sleep. The second one stays loaded, and answers without waking the first. With several [linked machines](machines.md), a second model serves only the requests sent to its own machine: one set up on a worker can't be named through the lead.

It is off until you choose a model for it. This has only been tried on stand-ins, not yet on a real graphics chip.

## Sleep when idle

The engine can stop when nobody uses it, and give its memory back. The next message wakes it. This is off until you turn it on.

## With Agent World or Folding@home on too

- **You and your apps always go first.** A request drops [Agent World](agent-world.md)’s turn and stops [Folding@home](folding.md). If the model sleeps, the request wakes it.
- **Sleep when idle** counts only you and your apps. Agent World and Folding@home don’t keep the model awake, and don’t wake it.
- **Agent World** plays only while the model is awake.
- **Folding@home** folds whether the model sleeps or not, and goes on while Agent World takes a turn. Both then go a bit slower.

## Performance mode

Under **Settings**, **Power**, you choose how much power the machine may use. Balanced is the recommended one. Some machines don't let halOS choose.

## If a model does not start

halOS tries to keep you running by itself. It does at most these two things, one time each:

1. It starts the same model **the way it last worked**: the settings, adapters and models on the NPU it had then. If it failed right after an update of the model, the version before comes back. If it failed after an engine update, and no other model has run on the new version yet, the engine version before is used again.
2. If that doesn't work either, it starts **the model that worked before**, with its own settings. Its adapters stay as you have them now.

**Overview** and the engine's page then say what happened, what the engine reported, and which settings differ from the ones that worked. **Try again** starts what failed once more, with the same settings and adapters. **Dismiss** puts the note away. If halOS switched to another model, the one that failed keeps your settings for the next time you choose it. After a version of the engine was taken back, install the newer one under **Version** to try it again. Where halOS would replace settings you chose but hadn't used yet, it first keeps them under **Setups**, as **Your changes from before**.

halOS does not switch to another model if you had stopped the engine, or if exactly what ran last fails to start again, because then something else is wrong. It never downloads anything for this. It does the same when the machine starts, and at a restart that you set for later.

If nothing can be started, the page says why. Most often the model needs more memory than is free. Pick a smaller model or lower the memory for conversations. **Log and container** shows what the engine reported.

# Engine settings

The engine is the program that runs a model. **Engines** lists them by what they make.

For **chat**, halOS has **Halogen**, and **llama.cpp** for GGUF files, which most models on Hugging Face come as. One runs at a time, and using a model switches to its engine. llama.cpp has not yet been tried on real hardware.

An engine marked **Experimental** is new and not proven on this hardware. It may fail to start or answer wrongly. It is listed last, its models are never suggested, and nothing of it is downloaded until you choose one. There is one so far, [Tessera](https://github.com/kindlingai/tessera), with three models under **Models**. Apps have to send the model's own name to it, as **Connect an app** shows it. The dashboard shows less about it than about the others, and halOS doesn't update it by itself.

For **music and sound effects**, it has **audio.cpp**. It runs beside your chat model, starts by itself when a sound is asked for, and has no settings. See the article on music and sound effects.

Each engine has a link to its own issues on GitHub, for problems with the engine itself. The **Loom** tab links to textiles, where the packages come from. Report problems with halOS with **Report an issue**.

**Check for updates** on the Engines page looks for newer versions, and **Update** asks whether to restart now or later. **Choose version** runs another version that halOS's maker has approved, an older one too. It stays until you choose another. audio.cpp is updated with halOS.

Open **Engines** and choose **Settings**.

You don't need to change anything: halOS uses recommended settings for each model. The memory bar at the top follows your changes, before you apply them. **Make it fit** lowers what is too much.

Changes count when you choose **Restart and apply**. Answers being written then stop.

## GPU and NPU

The **GPU** is the graphics part of the processor, and it runs the main model. The **NPU** is a second, low-power part for small helper models, such as turning speech into text. Without the NPU you can turn off the **IOMMU**, which makes the GPU read a little faster and protects the machine less. The page says what you give up before you choose.

## Sleep when idle

The engine can stop when nobody uses it, and give its memory back. The next message wakes it. This is off until you turn it on.

## Performance mode

Under **System**, you choose how much power the machine may use. Balanced is the recommended one. Some machines don't let halOS choose.

## If the engine does not start

The page says why. Most often the model needs more memory than is free. Pick a smaller model or lower the memory for conversations. **Log and container** shows what the engine reported.

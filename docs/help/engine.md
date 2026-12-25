# Engine settings

The engine is the program that runs a model. halOS has three: **Halogen**, **llama.cpp** for GGUF files, which most models on Hugging Face come as, and **Loom**, AMD's own server for Loom programs. One runs at a time, and using a model switches to its engine. llama.cpp has not yet been tried on real hardware.

**Loom** is experimental: it has not yet run a model on a graphics chip through halOS. It builds the model's program at each start, which takes a while. It runs its own ports of a few models, listed under Models, and apps can use its OpenAI compatible chat API, not the Anthropic one. Loom programs from the community still run on Halogen. Start with the small Qwen3 0.6B to see whether it runs on your machine.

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

# Connect an app

Other chat and coding apps can use the model on this machine. halOS speaks the same language as OpenAI and Anthropic, so most apps work.

1. Open **Connect an app** and pick your app. The settings there are filled in for this machine.
2. Create an **API key** when the page asks. A key is a password for one app. It is shown only once.
3. Copy the settings into the app.

The address is `http://` followed by this machine's address, then `/v1`.

Make one key for each app or device. Then you can revoke one without touching the others, and you see what each has used.

While HTTPS is off, others on your network could read what an app sends. An admin can turn HTTPS on.

## Memories

Apps can also share notes through halOS, so that what one learns the others know. **Connect an app**, then **Memories**, has the steps. See [Memories](memories.md).

## All addresses

**Connect an app**, then **All addresses**, lists every address an app can call on this machine, such as chat, search, pictures and speech. Each says what answers it right now:

- **Ready**: it answers.
- **Wakes when called**: the model sleeps or isn't loaded. The first request waits for it.
- **Starting**: try again in a moment.
- **Not available**: nothing here answers it yet. The line under it says why, and an admin can press **Set up**.

Put the address of this machine in front, such as `http://halos.local/v1/embeddings`. Search, decisions and safety checks come from small models on the NPU, which an admin picks under **Engines**.

## Files from an app

The API takes pictures, as `image_url` parts that hold the picture itself, when the model reads pictures. It doesn't take a PDF: an app has to send its text, or its pages as pictures, as **Chat** in halOS does. llama.cpp also has its own `input_video` part for video. Halogen's chat models take no video.

# Connect an app

Other chat and coding apps can use the model on this machine. halOS speaks the same language as OpenAI and Anthropic, so most apps work. For apps that speak Ollama, see below.

1. Open **Connect an app** and pick your app. The settings there are filled in for this machine.
2. Create an **API key** when the page asks. A key is a password for one app. It is shown only once.
3. Copy the settings into the app.

The address is `http://` followed by this machine's address, then `/v1`.

Make one key for each app or device. Then you can revoke one without touching the others, and you see what each has used.

While HTTPS is off, others on your network could read what an app sends. An admin can turn HTTPS on.

## Home Assistant and Ollama apps

Some apps only offer **Ollama** in their settings. halOS answers them as Ollama would, with the same keys, limits and costs as for other apps.

- **Home Assistant** (2026.4 or newer): add its **Ollama** integration with the address of this machine and an API key.
- **Other apps with a key field:** give them the address of this machine, without `/v1`, and the key.
- **Apps with only an address field:** use `http://halos.local/ollama/YOUR_KEY`, with this machine's address and your key in place of the example. Treat that address like a password: while HTTPS is off others on your network can read it, and a proxy in front of halOS may write it into its log. Give such an app a key of its own, with a limit, so that you can remove it alone.

**Connect an app** has both filled in for this machine. These apps can list and use models. They can't download or delete any.

## Memories

Apps can also share notes through halOS, so that what one learns the others know. **Connect an app**, then **Memories**, has the steps. See [Memories](memories.md).

## The halOS app

halOS also has its own app, for chatting from a computer or phone. It is new and there is nothing to download yet.

To pair it, open **Connect an app**, then **halOS app**, and press **Pair an app**. Type the address and the code into the app, or scan the QR code with a phone. The code works once, for 10 minutes. The app then talks to this machine on port 8739 over an encrypted connection of its own, so this works without setting up HTTPS.

A paired app is signed in as you, and counts against your limits. It can chat, see your chats, and keep projects: instructions and text files that the app sends with each chat in them. An answer goes on being written while you are away from the app, and shows when you come back. To use the rest of this page from the app, switch on **Manage halOS** for it, when you pair it or later in the list. The app can then do what you can do here, except what would give someone a lasting way in: passwords and passkeys, people, API keys, SSH, the recovery key, backups, the trusted proxy, joining machines, installing halOS and pairing more apps. Those need a browser, and so does switching this on for an app that is already paired. On a computer the app also shows an admin halOS's alerts as notifications while it is open. Whoever has the unlocked phone or computer can use what the app can, so leave it off if you only chat. Remove the app in the same place to sign it out. Changing your password or how you sign in removes your apps too.

A paired app can read and delete your chats and projects, so remove it if the phone or computer is lost. While an app is paired, anyone on your network can see that port 8739 is open, but it answers only paired apps and someone with a fresh code.

## All addresses

**Connect an app**, then **All addresses**, lists every address an app can call on this machine, such as chat, search, pictures and speech. Each says what answers it right now:

- **Ready**: it answers.
- **Wakes when called**: the model sleeps or isn't loaded. The first request waits for it.
- **Starting**: try again in a moment.
- **Not available**: nothing here answers it yet. The line under it says why, and an admin can press **Set up**.

Put the address of this machine in front, such as `http://halos.local/v1/embeddings`. Search, decisions and safety checks come from small models on the NPU, which an admin picks under **Engines**.

## Files from an app

The API takes pictures, as `image_url` parts that hold the picture itself, when the model reads pictures. It doesn't take a PDF: an app has to send its text, or its pages as pictures, as **Chat** in halOS does. llama.cpp also has its own `input_video` part for video. Halogen's chat models take no video.

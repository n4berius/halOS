# Lead and worker machines

This is for advanced use, and off until you turn it on. One halOS, the **lead**, can lead others, the **workers**, which run their models for it. Apps and chat keep using the lead's address.

## Pair two machines

1. On the lead, turn on **Add other machines** under **Settings**, **Other machines**.
2. On the other machine, choose **Join another halOS** under **Settings**, **Other machines**. It shows its address and a code.
3. On the lead, open **Machines**, choose **Add a machine**, and type both.

## What changes

Users, keys, limits and chats are on the lead. The lead can change a worker's model, update it and restart it. Every prompt and reply passes through the lead, which can cost a little bandwidth. Give each machine a fixed address in your router, so that they stay linked. A new name is followed by itself. After a new address:

- **Of the lead:** allow it on each worker's page.
- **Of a worker:** if the lead no longer finds it, open **Machines** on the lead, choose **Manage** and give the new address.

To remove a worker, open **Machines** on the lead, choose **Manage**, then **Remove**. If halOS says the worker didn't confirm, press **Leave** under **Settings**, **Other machines** on the worker too.

## Connect to halOS Nexus

[halOS Nexus](https://github.com/n4berius/halOS-nexus) is a separate web app that looks after several halOS machines. It is early and not released yet. From its page you can manage a machine's models and engines with their settings, copy models to it that Nexus keeps (so it doesn't download them itself), update halOS and the engines, see its alerts and logs, run its self-test and restart it. To connect a machine, choose **Connect to halOS Nexus** under **Settings**, **Other machines**, and type the address and code in Nexus. Nexus can then manage the machine and copy its users and API keys, so only connect to a Nexus that is yours. If you go back to a halOS older than 0.3.9 while connected, it treats Nexus as a lead and everyone can sign in on the machine again. 

While a machine is connected:

- An orange band at the top says that halOS Nexus manages it.
- **Only halos_admin can sign in on the machine.** Everyone else is signed out, their paired apps and invite links stop too, and they sign in at halOS Nexus instead. Nexus has no chat yet, and their chats stay on the machine.
- **API keys made on the machine are off**, and so is its own address for programs. Point them at halOS Nexus, with a key made there. This also means they stop while Nexus is down.
- Nexus passes on chat, completions, embeddings and reranking. Pictures, speech, music, agent memories, web search, the Ollama address and metrics can't be used by programs while the machine is connected.

**A network without internet.** This changes where halOS, containers and engine files come from. It is not a firewall and doesn't block the machine's other connections: that is your network's job. On the machine's **Status** page in Nexus, press **Send downloads through Nexus**. halOS's updates, engines and engine files then come from Nexus, and the machine checks them itself, as it always does. Nexus needs the internet, and the machine must reach Nexus on port 8741. Let's Encrypt and Folding@home are off, and models are copied from the **Library** in Nexus. Web search, the exchange rate and alerts that go out to the internet don't work without it. The clock is the machine's own, unless your network has a time server it finds. A machine that already has halOS 0.3.11 or newer can be connected and set up like this without ever having been online. Update an older one while it still has internet.

When the first machine is connected, Nexus offers to copy its users and API keys, so that programs only need the new address. Passwords stay as they are. People who sign in with a code or passkey are not copied (their passwords never leave the machine), and neither are limits, prices, chats or memories. Nothing on the machine is deleted. To disconnect, sign in as halos_admin and press **Disconnect** under **Settings**, **Other machines**. It works also when Nexus is gone for good. Then everyone can sign in again, and their chats, memories, keys and apps are as before.

This has not yet been tried on two real machines.

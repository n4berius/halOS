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

[halOS Nexus](https://github.com/n4berius/halOS-nexus) is a separate web app that looks after several halOS machines. It is early and not released yet. To connect a machine, turn on nothing first: choose **Join another halOS** under **Settings**, **Other machines**, and type the address and code in Nexus. A connected machine keeps working on its own: its users, keys and chats stay. To disconnect, press **Disconnect** there.

This has not yet been tried on two real machines.

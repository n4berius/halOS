# Memories

Apps such as coding assistants forget everything when you close them. Memories are short notes that halOS keeps for you, so that the apps you connect can look things up and write them down. What one app learns, the others know too.

Read and change them under **Chat**, then **Memories**. There you also search, add your own, **Download all** and delete.

## Connect an app

1. Open **Connect an app**, then **Memories**.
2. Press **Make a key**. Under **Memories** it has **Read and write**. Choose **Read only** for an app that should only look.
3. Follow the steps for your app. Claude Code, Codex, OpenCode, Cline and Zed have their own, and other apps that speak MCP can use the same address.
4. Add the line the page shows to the app's instructions file. An app looks at its memories only when its model decides to, and that line tells it to.

A key can use memories only if you choose so when you make it. Keys you made before can't. Only you can give a key that right for your memories, and service tokens never get it.

The model doesn't have to run on this machine. halOS's own **Chat** doesn't use memories yet.

## Who sees them

- You see yours. Others can't open them on halOS's pages, admins included.
- Admins see how much room each person takes, and can remove a user, which deletes that user's memories.
- Someone who sets a new password for your account, or has the machine itself in their hands, can still get at them. Don't keep passwords or keys in a memory.
- Every app with a key of yours that may read can read all your memories.

## Trust

A memory is read by later apps and models. Something false or harmful in it, for example copied from a web page, can mislead them. Each memory says which key saved it. Give **Read and write** only to apps you trust, and delete what looks wrong.

## Room

Each person has 100 MB, and everyone together 1000 MB, unless an admin changes it: under **Users and keys**, then **Limits**, or for one person under **Users**, **Change**. When it is full, saving is refused and the app is told why. Nothing is deleted to make room. One memory holds up to 64 KB of text, and a person can have 10,000. The room counts what you save. The search index takes some space on the drive on top of that.

Deleting a memory also takes its words out of the database and the search. The drive may still hold the old encrypted data for a while.

## Older versions

If you go back to a halOS from before Memories, they stay on the machine but can't be used. They are there again after you update. You may then need to make your apps' keys again, and set the room again.

## Backups

Memories are kept encrypted on the machine. Settings backups leave them out: use **Download all** for a copy. halOS has no way yet to load that file back.

After a settings backup is restored on a fresh machine, apps' keys can't use memories until their owner makes them again. The keys of the admin who restores it keep the right.

## For your own programs

Send an API key that may use memories as `Authorization: Bearer YOUR_KEY`.

- `GET /v1/memories?q=words&project=name` searches for any of the words, also at the start of a longer word. Without `q`, it lists the newest first, 100 at a time. Add `offset=100` for the next.
- `POST /v1/memories` with `{"title": "…", "text": "…", "project": "…"}` saves one.
- `GET`, `PUT` and `DELETE /v1/memories/ID` read, write over and delete one.
- MCP is at `/v1/mcp` (Streamable HTTP).

While HTTPS is off, others on your network could read what an app sends. An admin can turn HTTPS on.

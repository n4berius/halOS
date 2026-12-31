# Web search

A model only knows what it learned before it was made. With web search, the apps and agents you connect can search the web and read pages through this machine. It also works with a model that runs here.

There is no search page for people, and halOS's own **Chat** doesn't use it yet. It is off until an admin turns it on.

## Turn it on

1. Open **Settings**, then **Web search**.
2. Turn on **Web access for apps**.
3. Under **Search with**, choose one and press **Save**:
   - **SearXNG** costs nothing and needs no account. Press **Install SearXNG**. It asks search sites for your apps, and they often refuse it, so some searches find nothing.
   - **Brave** or **Tavily** need an account with them and the key they give you. Both give some searches free each month and charge for more. Check their terms, above all before others share your key.
4. Press **Try a search**.

## Connect an app

1. Open **Connect an app**, then **Web search**.
2. An admin presses **Make a key**. Under **Web** it has **Search and read**.
3. Follow the steps for your app.

A key can use the web only if an admin chooses so when making it. Keys made before can't, and service tokens never get it. An app that also uses your memories can do both with one key, but read **Trust** below first.

## Limits

Each key has 100 searches and 300 pages a day. All keys together have 1,000 searches a month, so that a paid service can't run up a bill. An admin can change these under **Settings**, **Web search**. A day and a month start at midnight UTC.

## What it reads

halOS reads pages and PDFs as plain text. It has no web browser, so a page that only appears after running its scripts comes out empty or in part.

It obeys a site's `robots.txt`, asks each site slowly, says that it is halOS, signs in nowhere and keeps no cookies. It doesn't get around blocks or captchas.

It reads only the public internet, on the usual web ports: never this machine, your home network or other machines linked to it.

## Who sees what

- With **Brave** or **Tavily**, they see what is searched, under your account.
- With **SearXNG**, the search sites see it, coming from your internet address. Some, such as Wikipedia, are also told that it is halOS that asks.
- A site that is read sees your internet address.
- halOS counts searches and pages for each key. It keeps neither the words nor the addresses.

While HTTPS is off, others on your network could read what an app sends. An admin can turn HTTPS on.

## Backups

A settings backup holds these settings, with your Brave or Tavily key. Keep the file safe.

## Trust

A page or a search result is written by strangers, and can contain words meant to steer your agent. halOS tells the agent that it comes from the web, but that can't stop a model from believing it.

A tricked agent could send private things out, inside a search or an address. A page can ask the app to send what it remembers to another address. If the same key may write memories, it could also save a false one. Give a key only what the app needs, and use separate keys for the web and for your memories if you can.

## For your own programs

Send an API key that may use the web as `Authorization: Bearer YOUR_KEY`.

- `POST /v1/web/search` with `{"query": "…", "count": 8}` gives `results`, each with `title`, `url` and `text`.
- `POST /v1/web/read` with `{"url": "https://…"}` gives `title` and `text`. A long page comes in parts: send `offset` with the number in `more` for the next. Each part counts as a page.
- MCP is at `/v1/mcp`, with the tools `web_search` and `web_read`.

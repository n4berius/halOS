# Library docs

A model only knows the libraries it learned before it was made, and often mixes up versions. With library docs, halOS keeps a copy of the documentation of the libraries you use, and your agents search it. It also works with a model that runs here.

It is off until an admin turns it on. halOS's own **Chat** doesn't use it.

## Turn it on

1. Open **Settings**, then **Library docs**.
2. Turn on **Library docs for apps**.
3. Press **Add a library**. Choose what it is, type its name, and press **Get it**. Leave **Version** empty for the newest, or type the one you use, such as 14.

halOS finds a package's project on GitHub and reads the documentation files in it. Translations, tests and code are left out. Some projects keep their documentation in a project of their own: for React, choose **Project on GitHub** and type `reactjs/react.dev`. You can also give the address of one text file, such as a site's `llms-full.txt`.

## Connect an app

1. Open **Connect an app**, then **Library docs**.
2. An admin presses **Make a key**. Under **Library docs** it has **Look things up**.
3. Follow the steps for your app.

A key can use the docs only if an admin chooses so when making it. Keys made before can't, and service tokens never get it.

## Agents can ask

An agent that misses a library can ask for it. It shows under **Settings** → **Library docs** → **Asked for by your agents**, and nothing is downloaded until an admin presses **Get it**.

## Check code

halOS doesn't run your code or check it for you. Your agent does that on your computer, against the documentation it finds here.

## Versions and space

Each version is kept on its own, so two projects can use different ones. **Check for updates** fetches newer documentation. A library you added without a version moves to the newest one. Turn on **Look for updates every week** to do this without the button.

Newer documentation replaces the old without anyone reading it first, so what your agents find can change on its own. Leave the weekly look off if you want to choose when.

All libraries together may hold 1 GB of text, and one up to 100 MB. You can change the first under **Space**.

The documentation isn't in your settings backup. Add the libraries again after moving to a new machine.

## Privacy

A search stays on this machine. Downloading does not: GitHub, npm, PyPI or crates.io see which project this machine asks for, and from which internet address.

## Trust

Documentation is written by others, and can contain words meant to steer your agent. halOS tells the agent to treat it as information only, but that can't stop a model from believing it. Add libraries you trust.

Each library shows its licence and where it came from. The copy is for your own use.

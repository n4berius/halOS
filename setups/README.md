# Ready-made setups

`setups.json` holds the settings people can pick with one click on an engine's page. It is built into halOS, so a new setup arrives with the next halOS update.

## Add yours

The easy way: in halOS, open your engine's settings, choose **Share yours**, and post the text in an issue. A pull request that adds it to `setups.json` works too.

A setup says:

- which engine and models it is for (`models` for halOS's own model ids, `repos` for others on Hugging Face),
- the settings it changes,
- where it comes from. `kind` is `engine` (the engine's makers), `model` (the model's maker), `user` (somebody who runs it) or `halos` (worked out from the settings, not measured). Say in `note` what was run, on which machine and engine version. Don't add speeds nobody measured.

Only the settings listed under `shareable` may be used. Paths, folders, names and free text are left out on purpose, because people copy setups from others. `cargo test` checks every setup against the engine files.

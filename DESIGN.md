# halOS design

How halOS looks, and how to build a new page that looks like the rest. It is for people and coding agents, and
follows the nine-part [DESIGN.md](https://github.com/VoltAgent/awesome-design-md) format. The values here are
copied from `ui/src/styles.css` and `ui/src/frame.css`. When they differ, the code is right: fix this file.

This file in the [halOS repository](https://github.com/n4berius/halOS/blob/main/DESIGN.md) is the source. halOS's
other apps keep word-for-word copies, so change it in halOS first. Paths such as `ui/...` are in halOS.

## 1. Visual theme

A quiet tool for running AI models at home. Flat surfaces, thin lines, one blue accent, and room around things.
It is read by people who don't know Linux, often on a phone, so every state is said in words and every page
says what to do next.

- Sections are separated by lines and space. Boxes are for things you pick between or compare, and for text
  you copy.
- Light and dark are neutral and follow the system.
- No decoration that carries no meaning. The seasonal touches and the sign-in page are the exceptions.

## 2. Colours and what they are for

Always use the variable, never the value.

| Variable | Light | Dark | For |
| --- | --- | --- | --- |
| `--bg` | `#fcfcfb` | `#161618` | the page |
| `--pn` | `#fff` | `#1d1d20` | fields, dialogs, popups |
| `--side` | `#f4f4f1` | `#111113` | the sidebar, text to copy |
| `--side-hover` | `#eaeae6` | `#1d1d20` | a row under the pointer |
| `--on` | `#e4e4df` | `#27272b` | the chosen row, your own chat message |
| `--ink` | `#1a1b1e` | `#e9e9ea` | text |
| `--mut` | `#62666e` | `#9a9ca3` | text that explains |
| `--ln` | `#e7e7e3` | `#2a2a2e` | lines between things |
| `--ctl` | `#cfcfc9` | `#3d3e43` | borders of controls |
| `--fr` | `#ecece8` | `#27282c` | empty track of a bar, plain label |
| `--ac` | `#1f4ad6` | `#8ba8ff` | links and focus |
| `--btn` | `#1f4ad6` | the same | the main button |
| `--acs` | `#eef2ff` | `#232a40` | a note, "installing" |
| `--halo` | `#2456e6` | `#7d9bff` | the logo's halo, the tour |

States have a text colour and a tint: `--ok`/`--okb` (green, working), `--wa`/`--wab` (amber, look at this),
`--er`/`--erb` (red, broken or destructive). Charts and memory bars use `--s1` to `--s6`, in that order.

`--managed` (orange, `#ff9a3c`, dark letters, the same in light and dark) is only for the band that says
halOS Nexus manages the machine.

## 3. Type

Hanken Grotesk for everything, JetBrains Mono for code, keys, addresses and file names.

| | Size | Weight |
| --- | --- | --- |
| Page title (`h1`) | 17 px | bold |
| Section (`h2`) | 15 px | bold |
| Part (`h3`) | 14 px | bold |
| Text | 14 px, line height 1.5 | 400 |
| Small (`.sm`), labels | 13 px | 400 to 500 |
| Chat messages | 15 px, line height 1.6 | 400 |
| A headline number (`.big`) | 24 px | bold |

Numbers that are compared use `font-variant-numeric: tabular-nums`.

## 4. Parts

Use what `ui/src/ui.tsx` has before making a new one.

| Part | How it looks | In code |
| --- | --- | --- |
| Button | outline; one solid blue one for a page's main action; red text to delete | `Btn`, `.b`, `.p`, `.d` |
| State | a tinted label, with a dot when it says how something is doing | `Chip`, `EngineChip` |
| Progress | a thin bar; under the name of a download; grey when paused, red when it failed | `Bar` |
| Text to copy | a box with the file or place it goes in as its heading, and **Copy** there | `CodeBox` |
| One line to copy | the line, and **Copy** beside it | `CopyLine` |
| Nothing here yet | a dashed box: an icon, what it is for, and a button for the next step | `Empty` |
| A number over time | a small line under the number, with the numbers said in words or a chart elsewhere | `Spark` |
| Search | a box in the sidebar with its shortcut; a button beside the logo on a phone | `.findbox` |
| Table | rows that become cards on a phone, each value with its column's name | `.t.cards`, `data-l` |
| Tabs, switch, dialog, message | | `Tabs`, `Toggle`, `Dialog`, `say` |

## 5. Layout

Corners are 10 px (`--radius`) and 7 px (`--radius-s`). Controls are 34 px high with a mouse and 44 px on touch
(`--tap`). Parts of a panel are 14 px apart (`--gap`), panels 28 px (`--gap-page`). The sidebar is 244 px. A page
is at most 1240 px wide, text-heavy pages 920 px, a chat 780 px.

### Where a new thing goes

| It is | It goes | For example |
| --- | --- | --- |
| A thing you go to and work with | One line in `PLACES` in `ui/src/app.tsx`, in the group Run, Share or Machine | Benchmarks, linked machines |
| A setting | One line in `SECTIONS` in `ui/src/shell.tsx`, with words that search finds it by | A reverse proxy, phone alerts |
| Something made with a model | Under Chat: `SIDE` in `ui/src/shell.tsx` | Pictures, speech |
| A view of one thing | A tab on that thing's page | An engine's Loom tab |
| An action on one thing | A button on its row or in its header | A new key |

Keep sidebar groups short — aim for about five lines in `PLACES` and `SECTIONS`, and split before a group grows
hard to scan. Extras in Chat's `SIDE` list appear as they are turned on, and tab rows fade and scroll sideways
when a page has more than five tabs. The menus and Ctrl K are built from the same lists, so a new page or
setting shows up in both.

## 6. Depth

Flat. Only what lies over the page has a shadow: popups, menus, the message box of a chat, the settings window.
Popups and dialogs are solid, never see-through.

## 7. Do and don't

- Do write plain words, for someone who doesn't know Linux.
- Do say a state in words. Colour and a dot only help.
- Do keep explanations behind the **?** beside a title. Warnings stay on the page.
- Do give an empty page its next step.
- Don't put a side feature in the main menu. halOS is an inference server first: extras go under Chat.
- Don't box a section that is only being read.
- Don't add a second solid button to a page.
- Don't copy another product's logo, colours, typeface or words.

## 8. Phones and other widths

At 860 px and narrower the sidebar folds into **Menu**, and the settings window fills the screen. Every page and
dialog fits 360 px: nothing wider than the screen, no text on other text, nothing cut off. Add a new page to
`dev/phone_test.cjs`, with long names in its data, and look at the pictures
(`E2E_SHOTS=DIR node dev/phone_test.cjs`). `PHONE_WIDTHS=1024,1440` looks at wide screens the same way.

## 9. For coding agents

Read this file before you change what people see. Build from the variables and the parts above. A prompt that
works: "Add this page following DESIGN.md: a title, sections divided by lines, one main button, an `Empty` when
there is nothing yet, and check it at 360 px."

[halOS Desktop](https://github.com/n4berius/halOS-desktop) and its Android app follow the same look
(`src/styles.css` there). Today they differ in these ways:

- Buttons are bold (700, the web page 500), and `h2` is 18 px (15) and `h3` 15 px (14).
- Code is set in the system's monospace font, not JetBrains Mono.
- The Android screen around **Manage halOS** has colours of its own, a shade off `--bg`, `--ink` and `--ac`.
- The parts in section 4 marked `CodeBox`, `Empty` and `Spark`, and the tinted states, are in the web page only.

Where ideas came from: [ui/INSPIRATION.md](https://github.com/n4berius/halOS/blob/main/ui/INSPIRATION.md).

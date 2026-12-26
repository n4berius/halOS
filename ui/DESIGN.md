# How the web UI is put together

## Where a new thing goes

| It is | It goes | For example |
| --- | --- | --- |
| A thing you go to and work with | One line in `PLACES` in `src/app.tsx`, in the group Run, Share or Machine | Benchmarks, linked machines |
| A setting | One line in `SECTIONS` in `src/shell.tsx`, with words that search finds it by | A reverse proxy, phone alerts |
| Something made with a model | Under Chat: `SIDE` in `src/shell.tsx` | Pictures, speech |
| A view of one thing | A tab on that thing's page | An engine's Loom tab |
| An action on one thing | A button on its row or in its header | A new key |

A sidebar group holds at most five lines, and a page at most five tabs. A sixth means splitting.
The menus and Ctrl K are built from the same lists, so a new page or setting shows up in both.

## The look

- Sections are separated by lines and space. Boxes are for things you pick between or compare.
- One blue button on a page, for its main action. The rest are quiet.
- Controls are 34 px high with a mouse and 44 px on touch.
- A dot and a word show a state.
- Explanations go behind the ? beside the title. Warnings stay on the page.
- Light and dark are neutral and follow the system.
- Every page and dialog fits a phone: add new ones to `dev/phone_test.cjs`.

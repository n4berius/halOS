# halOS on your computer and phone

An app for your own halOS: chat with the model that runs there, keep projects, and on a computer let it work with the files in a folder. The code is in [halOS-desktop](https://github.com/n4berius/halOS-desktop), which also holds the Android app.

> [!WARNING]
> **There are no downloads yet.** The checks of each change build the Linux packages and an Android APK and try them on a virtual screen and an emulator. The app hasn't been proven on many real computers or phones.

![A chat in the app on a computer](images/apps/chat.webp)

<sub>The app's own pages with sample data.</sub>

## What it does

- **Pairs with your halOS** by a one-time code from its web page: **Connect an app**, **halOS app**, **Pair an app**. The connection is encrypted, without setting up HTTPS.
- **Chats** with the model that runs there. Your chats are kept on halOS, so they are the same as on its web page.
- **Keeps projects**: instructions and text files that go with each chat in them, the same on your computer and your phone. Add tool servers (MCP) and skills, and the model asks before it uses one.
- **Works in a folder**, on a computer only (Code Mode). It reads and searches by itself, and asks before it changes a file or runs a command.
- **Manages halOS and shows its alerts**, for admins, once you switch that on for the app.

## Projects

![A project with its instructions, files and tools](images/apps/project.webp)

## Code Mode

![The app changing a file in a folder](images/apps/code.webp)

## On a phone

<img src="images/apps/phone-chat.webp" alt="A chat on a phone" width="260"> <img src="images/apps/phone-chats.webp" alt="The list of chats on a phone" width="260"> <img src="images/apps/phone-project.webp" alt="A project on a phone" width="260">

## Which systems

| System | State |
|---|---|
| Linux (deb, rpm, Flatpak) | Built by the checks, not published |
| Android (an APK you install yourself) | Built by the checks, not published |
| Linux AppImage, Windows, macOS | Planned |

You need halOS 0.2.7 or newer for chat, and 0.3.2 or newer for projects. To build the app yourself, follow [its steps](https://github.com/n4berius/halOS-desktop/blob/main/CONTRIBUTING.md).

# Built-in apps

The apps that come with Yggdrasil, each in the same egui look (packages/yggdrasil-ui). Apps offered in Agora aren't listed here: they're
in the operating system's catalog. Every picture is a 1920×1080 desktop with made-up data (an example account, computer,
files and numbers); how they are made: [SCREENSHOTS.md](SCREENSHOTS.md). Each app's keys: [SHORTCUTS.md](SHORTCUTS.md).

A file, a disk and a download have the same size everywhere: counted in steps of 1024 as Windows does, so a disk sold as 1 TB has
932 GB (`yggdrasil_conf::size::human_size`).

## Settings

Every setting of the desktop and the computer in one window: Wi-Fi & network, Bluetooth, Displays, Sound, Peripherals, Power,
Appearance, Apps, Games, Security, Users, Date & time and the rest. Pages for what the operating system adds (an assistant, a
security monitor) appear only when it provides them. Every page with a picture: [APPS_SETTINGS.md](APPS_SETTINGS.md).

![Settings > Appearance](../assets/screenshots/settings-appearance.png)

## Minos, the file manager

Tabs, places, details with chosen columns, colored tags, a preview pane, queued copies and moves, and cloud drives. It's also
every app's open and save dialog (through the portal). Right-click > Remove hidden info and Remove location sounds write a cleaned
copy beside a file, and Convert to one in another format, without sending it anywhere. If a drive can't be ejected, Minos lists the
apps that are still using it, and you can show or end them. Keys and menus: [keys/minos.md](keys/minos.md).

![Minos: tabs, places, details](../assets/screenshots/minos-explorer.png)

![Minos: right-click > Tags, and the tags in the left pane](../assets/screenshots/minos-tags.png)

![Minos: right-click > Remove location sounds and Remove hidden info](../assets/screenshots/minos-privacy-menu.png)

![Minos's own settings](../assets/screenshots/minos-settings.png)

## Agora, the app store

The operating system's catalog, the Arch repositories, the AUR and Flathub in one place, with apps whose name imitates another
marked "Look-alike name": [MARKETPLACE.md](MARKETPLACE.md).

![Agora](../assets/screenshots/marketplace.png)

## Notes

Plain text in tabs, laid out like Windows 11's Notepad. Every tab is kept on disk as it is typed, so closing never asks to save
and the tabs come back after a restart or a crash. Markdown files open formatted (headings, lists, tables, pictures, code), and
Ctrl + E switches a tab to its source and back. It is Saga, which has its own repository:
[Artifex-Technologies/Saga](https://github.com/Artifex-Technologies/Saga) (the keys: its
[docs/KEYS.md](https://github.com/Artifex-Technologies/Saga/blob/main/docs/KEYS.md)).

![Notes](https://github.com/Artifex-Technologies/Saga/raw/main/docs/screenshots/notes.png)

A Markdown file formatted, and the same file as its source after Ctrl + E:

![Notes: a Markdown file formatted](https://github.com/Artifex-Technologies/Saga/raw/main/docs/screenshots/notes-markdown.png)

![Notes: the same file as Markdown source](https://github.com/Artifex-Technologies/Saga/raw/main/docs/screenshots/notes-markdown-source.png)

## Calculator

A basic calculator with a history. Widen the window for a scientific calculator: [keys/calculator.md](keys/calculator.md).

![The calculator](../assets/screenshots/calculator.png)

In a wider window it has the scientific keys and the history beside them.

![The calculator with its scientific keys and the history](../assets/screenshots/calculator-scientific.png)

## Task Manager

Ctrl + Shift + Esc: the whole computer in live tiles above the list of apps (beside a card, integrated
graphics are iGPU), the selected app beside it, network and GPU columns, Efficiency mode, a Performance page for every graphics card, every app's connections and open ports, what was busy over time (a history that's off until you turn it on), startup apps, users, details, and services: [packages/taskmanager](../packages/taskmanager/README.md).

![The Task Manager: Performance, a graphics card's page](../assets/screenshots/taskmanager.png)

![The Task Manager: Processes](../assets/screenshots/taskmanager-processes.png)

![The Task Manager: Connections](../assets/screenshots/taskmanager-connections.png)

![The Task Manager: Over time](../assets/screenshots/taskmanager-history.png)

![The Task Manager: Performance, a disk's page](../assets/screenshots/taskmanager-disk.png)

![The Task Manager: Details as a tree](../assets/screenshots/taskmanager-tree.png)

## Event Viewer

The System, Application, Security, and Setup logs, the kernel's messages, and a log for each desktop app and service, with
levels, filters, an entry's details, live updates, and export; and Problems, which lists each error and crash from the last 30 days once and shows what's
new since the last update: [packages/events](../packages/events/README.md).

![The Event Viewer: Problems (made-up entries)](../assets/screenshots/events-problems.png)

![The Event Viewer: the System log (made-up entries)](../assets/screenshots/events.png)

![The Event Viewer: Security, an entry's details open](../assets/screenshots/events-security.png)

## Sarina

Sarina's own window, in the app menu while Sarina is installed: one ongoing conversation as it happens, approval cards with the
text exactly as it would be sent (hidden characters written out), the conversations list with spoken ones marked, memory review
and tiers. Memory shows Sarina's notes as stars on a tree that can be turned, zoomed and searched, and as a list; a click opens a note, to read with its links working and to change. It talks only to Sarina's local socket and cannot give Sarina more than Sarina's host offers:
[packages/sarina](../packages/sarina/README.md). The picture is the window on its stand-in host (`yggdrasil-sarina --demo`, built with the `demo` feature).

![Sarina: a run waiting on an approval card before a command](../assets/screenshots/sarina.png)

![Sarina's notes as a tree made of their connections, the ones used for an answer glowing in gold](../assets/screenshots/sarina-notes.png)

## Lock screen and login screen

The lock screen and the login screen, each with selectable designs, the on-screen keyboard and power buttons:
[LOCKSCREEN.md](LOCKSCREEN.md), [LOGIN_SCREEN.md](LOGIN_SCREEN.md).

![The lock screen (the Split design)](../assets/screenshots/lock-screen.png)

![The login screen (the Split design)](../assets/screenshots/login-screen.png)

## Installer

Installs the operating system from its live medium; every page with a picture: [INSTALLER.md](INSTALLER.md#walkthrough).

![The installer's Welcome page](../assets/screenshots/installer-welcome.png)

## Other built-in apps

- **Video Player** (`yggdrasil-player`): videos and music, played with VLC's engine (libVLC). It doesn't look anything up online. A sound file
  shows its title, artist, and album in place of the picture. A title too long for the top bar scrolls slowly (it stops
  under the pointer; with reduce motion it ends in "…" and its tooltip has the whole title). Keys:
  [keys/player.md](keys/player.md).
  ![Video Player, paused](../assets/screenshots/player.png)
- **Picture Viewer** (`yggdrasil-pictures`): PNG, JPEG, HEIC (the photos of an iPhone), AVIF, GIF, WebP, JPEG XL, SVG, TIFF, BMP,
  ICO, TGA, QOI and PNM pictures, one after another from their folder, turned as the camera held them and in their own colors. A
  picture is untrusted: each one is read by a process of its own that can do nothing but hand the pixels over (no file, no
  network, no other program; a damaged picture can only end that process). T finds the words in a picture, to choose and copy like
  any text; it needs "Text recognition" from Agora, and nothing leaves the computer. Keys: [keys/pictures.md](keys/pictures.md).
  ![The Picture Viewer](../assets/screenshots/pictures.png)
  ![The words of a sign in a picture, some of them chosen](../assets/screenshots/pictures-text.png)
- **Clipboard** (`yggdrasil-clipboard`, Win + V): clipboard history and snippets: [keys/clipboard.md](keys/clipboard.md).
  ![The clipboard history](../assets/screenshots/clipboard.png)
- **Color Picker** (`yggdrasil-colorpicker`, Win + Shift + C): pick a color anywhere on the screen and copy it:
  [keys/colorpicker.md](keys/colorpicker.md).
  ![The Color Picker over a picture, the pixels under the pointer enlarged](../assets/screenshots/colour-picker.png)
- **Screen Ruler** (`yggdrasil-colorpicker --ruler`, Win + Ctrl + Shift + M): measures how wide and tall something on the screen is, in
  pixels. Point at it, or drag from corner to corner, then click to copy the size:
  [keys/colorpicker.md](keys/colorpicker.md#screen-ruler).
  ![Screen Ruler over the calculator, its lines running to the edges of a button](../assets/screenshots/screen-ruler.png)
- **Text from the screen** (`yggdrasil-shot --text`, Win + Shift + T): select an area or click a window to copy the words in it.
  It needs "Text recognition" from Agora, and nothing leaves your computer:
  [keys/lock-and-login.md](keys/lock-and-login.md).
- **Password box** (`yggdrasil-polkit`): administrator actions, Wi-Fi and VPN passwords, Bluetooth pairing, and the box of a
  restart that waits for an update. It says what's asking and needs only your password. The round i opens the details, with the command
  that will run. What was typed for another window as the box opened does not land in it: its field takes keys once none came for
  0.7 seconds, and says so. Escape and Deny (Cancel, for a network or a device) work at once. The dock, the taskbar and the window
  switcher show the box with the lock that is in it, in the accent and with every icon pack.
  It signs up with polkit, NetworkManager and BlueZ when the session starts, and again with each of them that starts anew (after an
  update, say) or only later (Bluetooth, with an adapter plugged in later). A box whose service goes while it asks closes, since
  nobody waits for its answer any more; so does the box of a question that is taken back (the program that asked for the
  administrator ended, say), and no other that is open.
  ![The password box, asked by an installation in Agora](../assets/screenshots/password-box.png)

# Keyboard shortcuts

The desktop's own (Win is the Super key) as Yggdrasil's compositor sets them, then each app's. The desktop's part
is made from the compositor's built-in table (`YGGDRASIL_WRITE_DOCS=1 cargo test the_shortcuts_doc_is_current` in
`packages/compositor` writes it again; a test fails while it is out of date); the apps' part, from "In the apps" on, is written
by hand. Settings > Peripherals > Keyboard > Shortcuts and the cheat sheet (Win + /) show the live list, your own additions
included; in Settings a click on a shortcut's keys gives it others.

## Windows

| Keys | What it does |
| --- | --- |
| Alt + F4 | Close the window (or hide it, for apps that keep running) |
| Win + Q | Close the window (or hide it, for apps that keep running) |
| Win + F | Full screen |
| Win + ↑ | Maximize or restore, or select the window above when tiling |
| Win + ↓ | Minimize, or select the window below when tiling |
| Win + W | Close the window (or hide it, for apps that keep running) |
| Win + Shift + M | Show minimized windows |
| Win + ← | Snap left, or select the window on the left when tiling |
| Win + → | Snap right, or select the window on the right when tiling |
| Win + T | Tile or float the window |
| Alt + Tab | Next window |
| Alt + Shift + Tab | Previous window |
| Win + Tab | Task view (not available yet) |
| Win + Shift + Z | Window zones for the active window |

## Desktops

| Keys | What it does |
| --- | --- |
| Win + Ctrl + ← | Previous desktop |
| Win + Ctrl + → | Next desktop |
| Win + Ctrl + 1-9 | Desktop 1-9 |
| Win + Ctrl + Shift + 1-9 | Move the window to desktop 1-9 |

## Apps

| Keys | What it does |
| --- | --- |
| Win + S | Talk to the assistant (tap to talk hands-free, tap again to end) |
| Ctrl + Alt + S | Talk to the assistant (tap to talk hands-free, tap again to end) |
| Win + V | Clipboard history and snippets |
| Win + E | Files (Minos) |
| Win + Return | Terminal |
| Ctrl + Shift + Esc | Task Manager (again to bring it to the front) |
| Win + Shift + C | Color picker |
| Win + Ctrl + Shift + M | Screen ruler |
| Win + Alt + − | Magnifier: zoom out |
| Win + Alt + 0 | Magnifier off |
| Win + Alt + S | Turn the screen reader (Orca) on or off |
| Win + Ctrl + O | Show or hide the on-screen keyboard |

## System

| Keys | What it does |
| --- | --- |
| Win | Start menu |
| Win + C | Calendar |
| Win + N | Notifications |
| Win + A | Quick settings (Fylgja's Controls in the macOS-style layout) |
| Win + B | Move keyboard focus between the notification, dock, and bar |
| Win + I | Settings |
| Win + L | Lock the screen |
| Win + / | Keyboard shortcuts |

## Mouse

| Keys | What it does |
| --- | --- |
| Win + Left drag | Move the window |
| Win + Right drag | Resize the window |
| Win + Alt + = | Magnifier: zoom in around the pointer |
| Ctrl twice | Find my mouse |

## Screenshots

| Keys | What it does |
| --- | --- |
| Print Screen | Screenshot (area, window, or screen) |
| Win + Shift + S | Screenshot (area, window, or screen) |
| Win + Shift + T | Copy text from the screen (area, window, or screen) |

## Media keys

| Keys | What it does |
| --- | --- |
| Volume up | Volume up |
| Volume down | Volume down |
| Mute | Mute |
| Microphone mute | Microphone mute |
| Play | Play |
| Pause | Pause |
| Next track | Next track |
| Previous track | Previous track |
| Stop | Stop |
| Brightness up | Brightness up |
| Brightness down | Brightness down |
| Display | Screens |
| RFKill | Airplane mode |
| WLAN | Airplane mode |
| NotificationCenter | Notifications |
| Favorites | Star key |
| Power button | During an update: shut down when it's finished |

## In the apps

Each app's main keys; the link has all of them.

| App | Main keys | All of them |
| --- | --- | --- |
| Top bar, dock, start menu, Fylgja | Esc closes any popup; in the start menu type to search, Enter opens; in Fylgja ← → move between sections, Enter opens one; Win + / any key closes the shortcuts card | [keys/panel.md](keys/panel.md) |
| Minos (files) | Ctrl + T / W new / close tab, Alt + ← / → back / forward, Ctrl + F search, Ctrl + L address, Ctrl + K go to a folder, Ctrl + Shift + P find an action, Ctrl + Z / Ctrl + Shift + Z undo / redo, F2 rename (also several), Ctrl + D put in the drawer, typing in the right-click menu finds an action there, Delete to the bin, Alt + Enter properties, Space look at a file large, F3 preview | [keys/minos.md](keys/minos.md) |
| Clipboard (Win + V) | ↑ ↓ move, Enter copies, Shift + Enter pastes, Tab history / snippets, Ctrl + P pin, Ctrl + N new snippet | [keys/clipboard.md](keys/clipboard.md) |
| Color Picker (Win + Shift + C) | arrows move one pixel, wheel zooms, Enter or click picks, Esc cancels | [keys/colorpicker.md](keys/colorpicker.md) |
| Screen Ruler (Win + Ctrl + Shift + M) | drag, or Space and the arrows, measures from corner to corner, wheel how much a color may differ, Enter or click copies the size, Esc cancels | [keys/colorpicker.md](keys/colorpicker.md#screen-ruler) |
| Screenshot, lock and login screens | screenshot: drag an area, click a window, Enter whole screen; lock: Enter unlocks, Esc clears; login: ↑ ↓ another user, F2 session, Tab the power buttons | [keys/lock-and-login.md](keys/lock-and-login.md) |
| Authenticator | type to search, ↑ ↓ move, Enter copies the code | [keys/authenticator.md](keys/authenticator.md) |
| Sarina | Enter sends, Shift + Enter starts a new line | [keys/sarina.md](keys/sarina.md) |
| Event Viewer | F5 read again, Ctrl + F find (Enter searches the whole log), ↑ ↓ move between entries, Enter and Escape open a problem and go back | [keys/events.md](keys/events.md) |
| Task Manager | F5 read again, ↑ ↓ choose a line, → ← open and close a group, Menu or Shift + F10 the line's menu | [keys/taskmanager.md](keys/taskmanager.md) |
| Calculator | type the sum, Enter works it out, Esc clears | [keys/calculator.md](keys/calculator.md) |
| Notes (Saga) | Ctrl + N / T new tab, Ctrl + W close tab, Ctrl + Tab next tab, Ctrl + S save, Ctrl + F find, Ctrl + H replace, Ctrl + Alt + Enter replace all, Ctrl + E Markdown formatted / source, Ctrl + Shift + E both views, Ctrl + \ tab to the side, Ctrl + Shift + D draw on a Markdown or .txt page, Ctrl + Z / Ctrl + Shift + Z undo / redo ink on a page, Alt + ← back after a link, Alt + Z word wrap, Ctrl + + / − / 0 text size, Ctrl + Shift + L sidebar | [Saga's KEYS.md](https://github.com/Artifex-Technologies/Saga/blob/main/docs/KEYS.md) |
| Picture Viewer | ← → step, + / − zoom, 0 whole, 1 real size, R turn, F full screen, I details, Delete trash, Ctrl + Z bring back | [keys/pictures.md](keys/pictures.md) |
| Video player | Space or K play / pause, ← → or J / L step, ↑ ↓ volume, M mute, F full screen, O open | [keys/player.md](keys/player.md) |
| 2048 | arrows, WASD or HJKL slide, U undo, N new game | [keys/2048.md](keys/2048.md) |
| Sudoku | arrows or HJKL move, 1-9 place, N notes, U undo, Shift + H hint, P pause | [keys/sudoku.md](keys/sudoku.md) |
| Window switcher (Alt + Tab, Yggdrasil's own compositor) | while Alt is held: Tab / Shift + Tab next / back, arrows move in the grid, Enter, letting go of Alt or a click switches, Esc cancels | [COMPOSITOR.md](COMPOSITOR.md#window-switching-alt--tab) |
| Settings, Agora, installer | no shortcuts of their own (Tab, Enter and typing as usual) | [keys/settings-agora-installer.md](keys/settings-agora-installer.md) |

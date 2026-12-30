<p align="center"><img src="docs/icon.png" width="112" alt="Yggdrasil icon"></p>

<h1 align="center">Yggdrasil</h1>

<p align="center">A desktop for Linux, written in Rust from the compositor to the calculator.</p>

<p align="center">
  <a href="docs/APPS.md">The apps</a> ·
  <a href="docs/SHORTCUTS.md">Shortcuts</a> ·
  <a href="docs/INDEX.md">Every page</a> ·
  <a href="docs/BUILDING.md">Build it</a>
</p>

<p align="center">
  <a href="https://github.com/Artifex-Technologies/Yggdrasil/actions/workflows/checks.yml"><img src="https://github.com/Artifex-Technologies/Yggdrasil/actions/workflows/checks.yml/badge.svg" alt="checks"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MPL--2.0-blue.svg" alt="License"></a>
</p>

<p align="center"><img src="assets/screenshots/desktop.png" width="860" alt="The desktop: the top bar, the dock, and notification pop-ups at the bottom right"></p>

Yggdrasil is the desktop of [Labyrinth OS](https://github.com/Artifex-Technologies/Labyrinth_OS) and
[LykanOS](https://github.com/Artifex-Technologies/LykanOS). **It depends on neither:** a system
[describes what it adds](docs/INTEGRATIONS.md), and Yggdrasil shows the matching features.

## What is in it

- **The desktop:** a top bar with a dock, or a taskbar with a start menu, and [Fylgja](docs/FYLGJA.md), the notch that shows music and messages.
- **The apps:** Settings, the file manager Minos, the app store Agora, a task manager, a calendar, a picture viewer, and [more](docs/APPS.md).
- **The way in:** the installer, the login screen, and a lock screen in several designs.
- **Its own compositor,** built on [Smithay](https://github.com/Smithay/smithay), which puts the windows on the screen.
- **For everyone:** a screen reader, larger text, less motion, and fonts that are easier to read. [Accessibility](docs/ACCESSIBILITY.md).

## What it looks like

<p align="center"><img src="docs/pictures/start-menu.png" width="860" alt="The start menu: pinned apps, every app, search, and your name with the power choices"></p>
<p align="center"><sub>The start menu, with pinned apps, every app, and search.</sub></p>

<p align="center"><img src="docs/pictures/minos.png" width="860" alt="Minos, the file manager"></p>
<p align="center"><sub>Minos, the file manager.</sub></p>

<p align="center"><img src="docs/pictures/settings.png" width="860" alt="Settings, the Appearance page"></p>
<p align="center"><sub>Settings. <a href="docs/APPS_SETTINGS.md">Every page has a picture</a>.</sub></p>

## Try it

The easiest way is the live image of [Labyrinth OS](https://github.com/Artifex-Technologies/Labyrinth_OS#download): it starts from a USB
stick and changes nothing on the computer. On the desktop, <kbd>Win</kbd> + <kbd>/</kbd> shows every shortcut.

Each program is a Cargo project of its own:

```sh
cd packages/calculator
cargo build --release      # into target/release, at the top of the repository
```

## More

| | |
| --- | --- |
| Every page about it | [Index](docs/INDEX.md) |
| What each folder under `packages/` is | [Packages](docs/PACKAGES.md) |
| Building, testing, and the version | [Building](docs/BUILDING.md) |
| The compositor | [Compositor](docs/COMPOSITOR.md) |
| What other projects rely on | [Contracts](docs/CONTRACTS.md) |
| What it is built on | [Third-party notices](THIRD_PARTY_NOTICES.md) |

<details>
<summary><b>The Artifex Ecosystem</b></summary>

| Repository | What it is |
| --- | --- |
| [Labyrinth_OS](https://github.com/Artifex-Technologies/Labyrinth_OS) | privacy- and security-first Linux distribution (CachyOS-based), made for gaming too |
| [LykanOS](https://github.com/Artifex-Technologies/LykanOS) | the security edition, built on the same desktop and tools |
| [Yggdrasil](https://github.com/Artifex-Technologies/Yggdrasil) | **this repository**: the desktop environment both systems use (panel, Settings, Agora, Minos, the compositor) |
| [Sarina](https://github.com/Artifex-Technologies/Sarina) | optional local AI assistant that runs on this computer |
| [Heimdall](https://github.com/Artifex-Technologies/Heimdall) | the security agent: watches the computer, its network and Sarina |
| [Limbo](https://github.com/Artifex-Technologies/Limbo) | disposable sandboxes for apps, Windows programs and untrusted files |
| [Kairos](https://github.com/Artifex-Technologies/Kairos) | frame generation for games (a Vulkan layer) |
| [Argus_App](https://github.com/Artifex-Technologies/Argus_App) | desktop console for the Flipper Zero (a qFlipper fork) |
| [Argus_Firmware](https://github.com/Artifex-Technologies/Argus_Firmware) | Flipper Zero firmware fork |
| [Daedalus_CAD](https://github.com/Artifex-Technologies/Daedalus_CAD) | 3D modelling and CAD (SketchUp-style) |
| [Icarus](https://github.com/Artifex-Technologies/Icarus) | vehicle diagnostics and tuning |

How they fit together: Sarina's [ECOSYSTEM.md](https://github.com/Artifex-Technologies/Sarina/blob/main/docs/ECOSYSTEM.md).

</details>

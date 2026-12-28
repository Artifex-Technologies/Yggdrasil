<p align="center"><img src="docs/icon.png" width="128" alt="Yggdrasil icon"></p>

# Yggdrasil

[![checks](https://github.com/Artifex-Technologies/Yggdrasil/actions/workflows/checks.yml/badge.svg)](https://github.com/Artifex-Technologies/Yggdrasil/actions/workflows/checks.yml)
[![License](https://img.shields.io/badge/license-MPL--2.0-blue.svg)](LICENSE)

**Yggdrasil** is a desktop environment written in Rust. It is the desktop of [Labyrinth OS](https://github.com/Artifex-Technologies/Labyrinth_OS)
and is built to be reused by other systems (LykanOS uses it too), so nothing here may depend on one
operating system: what an OS adds (an assistant, a security monitor, an installer's steps) it describes in integration files
([docs/INTEGRATIONS.md](docs/INTEGRATIONS.md)), and Yggdrasil shows the matching features.

Yggdrasil runs on its own compositor (`packages/compositor`, built on Smithay; [docs/COMPOSITOR.md](docs/COMPOSITOR.md)), with
Yggdrasil's own top bar, dock or taskbar ([docs/PANEL.md](docs/PANEL.md)), Settings, file manager, app store, lock and login
screens, password box and installer. The compositor draws on the hardware through DRM/KMS, nested in a window, or headless for
tests. Every program and helper of the desktop is Rust.

**How it is tested.** Every pull request, and `main` after each merge, runs the `checks` workflow in an Arch container: each crate is formatted, linted, tested and
audited; the panel runs a stress test for leaks on a headless compositor; Yggdrasil's own compositor runs headless with the
real programs on it, and the login screen runs in cage on three screens; the package recipes are parsed.

![The desktop: the top bar, the dock, and notification pop-ups at the bottom right](assets/screenshots/desktop.png)

![The start menu: pinned apps, every app, search, and your name with the power choices](assets/screenshots/start-menu.png)

## See also

- [docs/APPS.md](docs/APPS.md): the built-in apps, each with a picture
- [docs/INSTALLER.md](docs/INSTALLER.md#walkthrough): the installer, every page with a picture
- [docs/SHORTCUTS.md](docs/SHORTCUTS.md): every keyboard shortcut, the desktop's and each app's ([docs/keys/](docs/keys/)); on
  the desktop, Win + / shows the live list
- [docs/PACKAGES.md](docs/PACKAGES.md): every folder under `packages/` and the programs it builds
- [docs/PANEL.md](docs/PANEL.md), [docs/FYLGJA.md](docs/FYLGJA.md), [docs/NOTIFICATIONS.md](docs/NOTIFICATIONS.md): the top
  bar, dock and taskbar, the notch, notifications
- [docs/APPS_SETTINGS.md](docs/APPS_SETTINGS.md): Settings, every page with a picture
- [docs/COMPOSITOR.md](docs/COMPOSITOR.md): the compositor; [docs/REMOTE_DESKTOP.md](docs/REMOTE_DESKTOP.md): the
  desktop on a tablet; [docs/SAFE_MODE.md](docs/SAFE_MODE.md): Safe Mode
- [docs/LOCKSCREEN.md](docs/LOCKSCREEN.md), [docs/LOGIN_SCREEN.md](docs/LOGIN_SCREEN.md): the lock and login screens
- [docs/ACCESSIBILITY.md](docs/ACCESSIBILITY.md), [docs/THEME.md](docs/THEME.md), [docs/LIKI.md](docs/LIKI.md): accessibility,
  the look of other toolkits' programs, the icon pack
- [docs/INTEGRATIONS.md](docs/INTEGRATIONS.md), [docs/CONTRACTS.md](docs/CONTRACTS.md): what an operating system adds, and
  what other projects rely on
- [docs/SCREENSHOTS.md](docs/SCREENSHOTS.md): how every picture is made again
- [docs/LAPTOP.md](docs/LAPTOP.md), [docs/GAME_TIME.md](docs/GAME_TIME.md), [docs/ZONES.md](docs/ZONES.md),
  [docs/WEATHER.md](docs/WEATHER.md), [docs/MARKETPLACE.md](docs/MARKETPLACE.md), [docs/USERS_KEYRING.md](docs/USERS_KEYRING.md),
  [docs/ANDROID_ICON_PACKS.md](docs/ANDROID_ICON_PACKS.md): laptops, game time, snap zones, weather, Agora, the keyring, icon packs

## Version

`VERSION` is the system version, the same as Labyrinth OS's: every package built here has it, like an iPhone's built-in apps, as `VERSION-<build number>`; Settings > About shows it from `/etc/os-release`. How the numbers work and how to make a release: [Labyrinth_OS docs/VERSIONING.md](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/VERSIONING.md).

## Building

Every program is its own Cargo project (`cd packages/<name> && cargo build --release`); they all build into one shared folder,
`target/` at the top of the repository (`.cargo/config.toml`), so the libraries they share are compiled once. A program built
by hand is in `target/release/`. `packages/pkgbuilds/<name>/PKGBUILD` builds a package from the source next to it
(`makepkg -f` in that folder). Labyrinth OS builds them with its `labyrinth-publish-repo build` (only what changed), for any 64-bit CPU
(its `scripts/makepkg.conf`); a plain `makepkg` uses this machine's settings, which on CachyOS build for this CPU only. Tests: `cargo test` in each folder; CI runs them and `cargo audit`.

Some pages appear only when the operating system provides what they need (for example Settings > Security > Distress password needs
Labyrinth's `labyrinth-distress`, and the security monitor's pages need a `security` integration such as Heimdall's).

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for what is built on, under its own licences.

## Artifex Ecosystem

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

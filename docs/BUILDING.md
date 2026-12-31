# Building and testing Yggdrasil

The short version is the [README](../README.md).

**Yggdrasil** is a desktop environment written in Rust. It is the desktop of [Labyrinth OS](https://github.com/Artifex-Technologies/Labyrinth_OS)
and is built to be reused by other systems (LykanOS uses it too), so nothing here may depend on one
operating system: what an OS adds (an assistant, a security monitor, an installer's steps) it describes in integration files
([docs/INTEGRATIONS.md](INTEGRATIONS.md)), and Yggdrasil shows the matching features.

Yggdrasil runs on its own compositor (`packages/compositor`, built on Smithay; [docs/COMPOSITOR.md](COMPOSITOR.md)), with
Yggdrasil's own top bar, dock or taskbar ([docs/PANEL.md](PANEL.md)), Settings, file manager, app store, lock and login
screens, password box and installer. The compositor draws on the hardware through DRM/KMS, nested in a window, or headless for
tests. Every program and helper of the desktop is Rust.

## Building

Every program is its own Cargo project (`cd packages/<name> && cargo build --release`); they all build into one shared folder,
`target/` at the top of the repository (`.cargo/config.toml`), so the libraries they share are compiled once. A program built
by hand is in `target/release/`. `packages/pkgbuilds/<name>/PKGBUILD` builds a package from the source next to it
(`makepkg -f` in that folder). Labyrinth OS builds them with its `labyrinth-publish-repo build` (only what changed), for any 64-bit CPU
(its `scripts/makepkg.conf`); a plain `makepkg` uses this machine's settings, which on CachyOS build for this CPU only. Tests: `cargo test` in each folder; CI runs them and `cargo audit`.

Some pages appear only when the operating system provides what they need (for example Settings > Security > Distress password needs
Labyrinth's `labyrinth-distress`, and the security monitor's pages need a `security` integration such as Heimdall's).

## How it is tested

Every pull request, and `main` after each merge, runs the `checks` workflow in an Arch container: each crate is formatted, linted, tested and
audited; the panel runs a stress test for leaks on a headless compositor; Yggdrasil's own compositor runs headless with the
real programs on it, and the login screen runs in cage on three screens; the package recipes are parsed.

## Version

`VERSION` is Yggdrasil's own version (until 1.1.0 it was Labyrinth OS's): every package built here has it, as `VERSION-<build number>`. It goes up when a piece of work is finished. Settings > About shows the operating system's version, from `/etc/os-release`. How the numbers work and how to make a release: [Labyrinth_OS docs/VERSIONING.md](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/VERSIONING.md).

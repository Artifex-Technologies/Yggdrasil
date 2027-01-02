# Third-party notices

Yggdrasil's own code is under the Mozilla Public License 2.0 ([LICENSE](LICENSE)). What it is built on, or follows, keeps its own
licence, listed here.

- **EdenExplorer** (MIT, mtucciarone): its feature set and UX are the specification for `packages/minos`. No code is copied; if any is, its MIT copyright
  notice is kept here.
- **Omarchy** (MIT, David Heinemeier Hansson): the desktop model; consumed as upstream where possible.
- **Omarchy Lock Screen Explorer** (MIT, (c) 2026 SirJul1337): the Split lock screen design (`packages/lock`) is redrawn natively after it; no QML or Quickshell code is used.
- **omarchy-nightlight** (MIT, (c) 2026 Jeremy Langer): Night Light (the notch and Settings > Displays, `packages/yggdrasil-conf/src/nightlight.rs`) follows its design; the fade (one-minute hyprsunset profiles, even steps in mireds, cut to fit the schedule) is adapted from its `Panel.qml`.
- **Smithay** (MIT): the library `packages/compositor` is built on.
  `packages/compositor/src/state/frames.rs` adapts `update_primary_scanout_output` and `post_repaint` from anvil, Smithay's
  example compositor (MIT, (c) 2017 Victor Berger and Victoria Brekenfeld), with Smithay's notice kept in the file;
  `packages/compositor/src/state/present.rs` follows anvil's release order for fifo and commit timing (`pre_repaint`,
  `post_repaint`), rewritten, no code copied.
- The Rust crates each program depends on are listed in its `Cargo.lock`; `cargo audit` runs in CI.
- **Material Design Icons** (Apache 2.0, Pictogrammers): `night-light-symbolic` in `packages/liki/share/symbolic` is its `theme-light-dark`, the icon omarchy-nightlight shows.
- **Lucide** (ISC, Lucide Contributors; portions (c) Cole Bemis 2013-2022, Feather, MIT): the line icons in `packages/liki/share/symbolic` (volume, Wi-Fi, Bluetooth, power and the like), taken from `lucide-static` 0.468.0, their lines made into filled shapes, and renamed to the freedesktop symbolic names; `timer-symbolic` is not one of them but the Timer's own (`packages/timer`), and neither is `preferences-desktop-accessibility-symbolic`, which is Liki's own.
- **Omarchy plugins rewritten in Rust** (all MIT; their designs and behaviour followed, code written anew unless noted):
  - omarchy-agent-usage (robzolkos): `packages/agent-usage`.
  - omarchy-proton-authenticator ((c) 2026 DevSviat): `packages/authenticator`; its `pa-helper` is built unchanged from a pinned
    commit and installed with its own MIT licence.
  - omarchy-snipboard ((c) 2026 Jordan Kicklighter): `packages/clipboard`.
  - omarchy-timer ((c) 2026 nickmdrummer): `packages/timer`.
  - omarchy-speedup-browser-startup ((c) 2026 agentrby): `packages/browser-warm`.
  - omarchy-health-mode ((c) 2026 musgandapur645-sudo): `packages/health`; its reminder messages and default cadences are used, with
    its licence in `packages/health/data/UPSTREAM-LICENSE`.
  - Bluechip ((c) 2026 Chizzler), bt-battery ((c) 2026 joe93), omarchy-plugin-dualsense ((c) 2026 Atos Lins): `packages/gamepads`
    and `packages/controllers`.
  - omarchy-2048 ((c) 2026 Imran H.), after gabrielecirulli/2048 (MIT, (c) 2014 Gabriele Cirulli): `packages/game-2048`.
  - omarchy-sudoku-plugin ((c) 2026 Morganczech (gruut)): `packages/sudoku`.
- **omarchy-weather-nowcast** (Hizoul, GPL-3.0): only the idea of the rain view in `packages/weather`; no code is taken from it.
- **Natural Earth** (public domain, naturalearthdata.com), version 5.0.0: the time zone picker's map (`packages/tzpicker/data/world.bin`)
  is baked from `ne_50m_admin_0_countries` and `ne_10m_time_zones`, simplified (see `packages/tzpicker/README.md`). Made with Natural
  Earth.
- **tz database** (public domain, iana.org/time-zones): the countries' codes and names in `packages/panel/assets/countries.txt` come from
  its `iso3166.tab`, with some names written out.
- **Simple Icons** (CC0-1.0): the brand logos in `packages/liki/share/brand-icons`.
- **Pillow** (MIT-CMU, (c) 1997-2011 Secret Labs AB, (c) 1995-2011 Fredrik Lundh and contributors, (c) 2010 Jeffrey A. Clark and contributors): `packages/theme/cursors/src` (draw.rs, resample.rs, text.rs) is translated from Pillow 13.0's drawing, resampling and text code so ygg-cursors draws the cursors exactly as the Python script did with Pillow; the licence is in `packages/theme/cursors/src/NOTICE-Pillow` and installed with the package.
- **Noto Sans CJK** (OFL-1.1, (c) 2014-2021 Adobe, Reserved Font Name 'Source') and **Noto Sans Arabic** (OFL-1.1, (c) 2022 The Noto Project Authors): `packages/yggdrasil-ui/tests/fixtures`, a few letters of each (subsets made with fontTools) for the font fallback's tests, with their licence beside them in `OFL.txt`; they are not installed (the apps use the system's Noto fonts when present).
- **Aileron** (CC0-1.0, Sora Sagano, dotcolon.net): `packages/theme/cursors/src/aileron-subset.ttf`, the subset Pillow carries as its default font, used by ygg-cursors where Pillow used it.
- **CPython** (Python Software Foundation License 2.0): `packages/liki/src/argparse.rs` and `packages/liki/src/import/zip.rs` are written anew in Rust to behave as Python 3.14's `argparse` (parsing, help layout, messages) and `zipfile` (reading an archive) do, following their source closely so the tools that replaced Python scripts answer as the scripts did. No Python code is included.
- **Microsoft PowerToys** (MIT, (c) Microsoft Corporation): `packages/colorpicker` follows its Color Picker (a frozen screen, a loupe, copy formats); no code is taken from it.

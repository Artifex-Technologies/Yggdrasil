# Fylgja (the notch)

Named for the Norse spirit that follows a person for life. A tribute to hitodama: a black tab in the
top bar's middle that opens into a card. Hover to open, wheel to move between sections, move the
pointer away to close; or open it by a shortcut and use it with the keyboard alone (below). Code:
`packages/panel/src/fylgja.rs`.

## How it behaves

- Rest the pointer on the closed tab for about a moment and, if something is playing, a small card
  slides down with it (cover, title, artist, previous / play-pause / next). With nothing playing the tab
  just stays as it is; the wheel or a click on the tab still opens the full notch.
- The wheel (or a click on the card) opens the full notch. All six section titles are always shown in
  the black band along the top, the current one lit; scroll to move on, or click a title to go there. Moving the pointer away slides it back up.
- Opened by a shortcut it stays until Esc or a click outside, and it takes the keyboard: **Super+N** on Notifications, any
  section by a binding of my own (`fylgja N` in `shortcuts.conf`, N from 0 Controls to 5 Power; `yggdrasil-panelctl fylgja N`
  does the same). **Super+S**, a question for Sarina, grows a pill with a voice wave out of the notch instead (see Labyrinth's
  [SARINA_VOICE.md](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/SARINA_VOICE.md)); the clipboard
  history (**Super+V**) is a window of its own now (below).
- While open, the bar's black tab widens into the card so there is no separate bar or step.

## The keyboard

Since 2026-12-01 (YGG-215) the notch can be used without the mouse. It has the keyboard when a shortcut opened it (or after a
click on the card, when the pointer opened it); then:

| Keys | What it does |
| --- | --- |
| ← / → | Move between the section titles; past the last it goes round to the first, and back |
| Tab / Shift+Tab | The same, on / back |
| Home / End | The first title (Controls) / the last (Power) |
| Enter or Space | Open the section whose title has the focus |
| Esc | Close the drop-down over the card (Controls' list of sound outputs or Night Light's settings), else the notch |

The focus is a ring in the accent round the title, as the start menu rings its focused button. It shows only once a key was
used: a click or the wheel hides it, and the next key brings it back from the open section. Moving the focus opens nothing;
only Enter or Space does, as a click on the title does. The titles are one row, so ↑ and ↓ do nothing; what is inside a section
(the tiles, sliders and buttons) is still reached with the mouse only. A screen reader follows the focus: the titles are the
bar's buttons "Fylgja, Controls" to "Fylgja, Power" (`packages/panel/src/a11y.rs`), and the one with the ring has the reader's
focus. Nothing runs or redraws while no key is pressed.

Proof: the unit test `the_arrows_move_between_sections_and_enter_opens_one` (packages/panel, `fylgja::key_act`: moving, wrapping,
opening, Escape); `the_notch_is_used_with_the_keyboard_alone` in packages/compositor/tests/apps.rs, the panel on the headless
compositor (opened on Today by its shortcut it has the keyboard; Right rings Stats and then Notifications without opening them,
Enter opens Notifications, a click hides the ring, Right and Space open Wallpaper, Home then Left goes round to Power, Esc
closes it and gives the keyboard back, each seen in screenshots); and tests/a11y/panel_a11y.sh (Right puts a screen reader's
focus on "Fylgja, Stats"; closed, the panel holds no focus).

## Sections

Controls, Today, Stats, Notifications, Wallpaper, Power (in that order). The clipboard history, once a section here, is a window
of its own since 2026-10-25: `yggdrasil-clipboard` (Super+V), see [packages/clipboard/README.md](../packages/clipboard/README.md).

| Section | State |
| --- | --- |
| Controls | Built: tiles for Wi-Fi (tap = radio on/off, chevron = Settings), Bluetooth (same), Audio (tap = mute, chevron = a drop-down list of outputs over the card, shown only when there is an output), Night Light (tap = on/off, chevron = a drop-down under the tile with the temperature, 1,500-5,500 K, on a slider painted in the colours it gives, and a Night Light settings button that opens Settings > Displays, where the schedule and the gradual fade are; the icon is the one omarchy-nightlight shows, Material Design Icons' theme-light-dark; see below) and Dark mode; the master volume bar (click a point or drag to set the level; the app sliders drag too) with a caret, shown only while an app is playing sound, that drops down a mixer (every app playing sound, each with its own slider); and a now-playing card (left out, so the card gets shorter, when nothing is playing) with the cover (the browser's video thumbnail when the browser gives one), title, artist, buttons and progress |
| Today | Built: time with seconds, full date, number of open windows |
| Stats | Built: ring gauges for CPU (name, clock, process count), GPU (name, load, clock, VRAM used / total) and RAM (used / total, free); under them the disk (name, used / total), network speed now (down, up) and uptime; on the right the top apps by CPU or RAM (a switch), and an internet speed test. Read once a second only while Stats is showing. The speed test runs only when its button is pressed: it downloads about 40 MB and uploads about 15 MB against Cloudflare's speed servers (`speed.cloudflare.com`) with `curl` |
| Notifications | Built: grouped by app, newest group first; open a group to list them, click one to go to the app, Clear all (see NOTIFICATIONS.md). Replaced the old Apps section |
| Wallpaper | Built: thumbnails of the pictures Settings offers, click to apply (the panel draws the wallpaper itself and keeps the chosen picture's path in `~/.config/yggdrasil/wallpaper`; no KDE tool), pages |
| Power | Built: Lock, Sleep, Hibernate (when the machine can), Restart, Shut down |

## Night Light

Yggdrasil's own code since 2026-12-01 (YGG-219; hyprsunset, of the Hyprland project, did it until then), shared by the notch and
Settings > Displays (the same settings, shown as rows there): `packages/yggdrasil-conf/src/nightlight.rs`. What the screen shows
is worked out from the settings and the clock; the tint is a colour matrix (the light's colour at that temperature, red, green
and blue each scaled by its share) that the compositor puts into every screen's gamma table, set through its control socket
(`ctm set`, through yggdrasil-wm; `packages/compositor/src/ctm.rs`), and screens plugged in later get it too. One thread in the
panel (and one in Settings while it is open) sends it when it changes and wakes at most once a minute; nothing else is started.
The settings are kept in `~/.config/yggdrasil/nightlight.conf` (`key = value` lines); the old `~/.config/hypr/hyprsunset.conf`'s
first line is read once when that file is not there yet.

- Without a schedule the switch turns the light on and off and it stays that way, also after signing in.
- With a schedule the light is on from the turn-on time to the turn-off time. With the fade it eases in from the turn-on time
  and out from the turn-off time over its minutes, a step a minute, evenly in mireds (the idea from omarchy-nightlight). The
  switch overrides the schedule until it would next change the light: on until the end of the next fade out, off until the
  next turn-on (`~/.local/state/yggdrasil/nightlight-override`).
- A new temperature or schedule shows at once.

## Not verified yet

- The keyboard focus spoken by Orca on a real session (the test reads it from an accessibility bus of its own).
- Wi-Fi and Bluetooth toggles with a real adapter (the VM has none), Night Light on a real screen since it is Yggdrasil's own (the schedule, the fades, the hand switch and the file are tested, and the compositor's tint through its control socket headless), Dark mode from the tile, choosing another sound output (the VM has one), seeking by clicking the progress bar (not built: it is display only)
- Media buttons and the volume sliders against a real player (the VM has no audio; a stand-in player
  showed the card, cover and buttons drawing correctly).
- Per-app volume rows.
- Stats on real hardware: the NVIDIA readings (`nvidia-smi`; only the parsing is tested against a sample line), AMD (read from `/sys`, untested), Intel graphics (not read at all), the disk's model name on an NVMe drive, the CPU clock on a real machine. The VM showed CPU, RAM, disk, uptime, top apps and the speed test working (179 Mbps down, 33 up).
- The speed test is approximate (a few streams of a few MB); a gigabit line will read low.
- Super+V and Super+S pressed on a real keyboard. Under KDE they were written into `kglobalshortcutsrc`;
  now Yggdrasil's compositor binds them (`packages/compositor/src/shortcuts.rs`: Super+V opens
  `yggdrasil-clipboard`, Super+S talks to the assistant through `yggdrasil-panelctl`: a tap starts a hands-free conversation, a tap ends it).
- Hibernate in the Power section on real hardware.
- Cover pictures from the web (Spotify) are fetched once with `curl` and cached in
  `~/.cache/yggdrasil/fylgja/`.
- Seen once: the card sat 28 px too high after clicking a dot and I could not make it happen again.

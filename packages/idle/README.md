# yggdrasil-idle

Yggdrasil's idle manager: it watches how long you have been away (Wayland `ext-idle-notify`) and, with `mode = act` in
`~/.config/yggdrasil/idle.conf`, dims, blacks out the screen, shows the screensaver, locks, turns the screen off and sleeps.
Settings > Power writes that file; the program picks up changes without a restart.
A program that shows a video holds all of it off (a logind lock on `idle`); music in Yggdrasil's player only holds off
sleep, so the screen still goes dark and locks.

## When something holds the sleep

While programs are updated, or another program holds sleep, logind refuses to suspend or hibernate. Then the computer stays
awake, locked as the sleep would have locked it, and the sleep is tried again every minute until it goes or somebody is back.
idle.log says it once. A closed lid does the same (`src/lid.rs`). A film is something else: it holds the screen and the lock too,
and a sleep it held back is not made up for when it ends, since somebody is likely still there.

While the last update left something to repair (docs/PANEL.md, "A restart while programs are updated"), the computer only
suspends where it would hibernate, since a hibernated one has to start again; idle.log says so. A closed lid's
suspend-then-hibernate is a plain suspend then: a laptop that stays closed for long can run its battery empty that way. When it
wakes with the battery at 5 % or less, or gets there before it slept, it hibernates all the same.

## Keyboard and mouse lights

With "Keyboard and mouse lights off while dimmed" (Settings > Peripherals > Keyboard), the lights go off when the screen
dims, goes black or off, or shows the screensaver, and come back as they were when you are back (`src/lights.rs`):

- Razer keyboards, mice, keypads and mouse mats through openrazer's daemon on the session bus (when it runs; asking never
  starts it): each lighting zone a device has (the whole device, logo, scroll wheel, backlight, left and right strips). A
  mouse's own brightness can read 0 while its logo and wheel are lit, so every zone counts on its own.
- A laptop's keyboard backlight (`/sys/class/leds/*kbd_backlight*`) through logind, which lets the signed-in user set it.

Only what was lit is turned off and remembered. What to put back is written in full to `~/.local/state/yggdrasil/lights-off`
before anything goes dark, so a session that ends while the lights are off (log-out, reboot, crash) loses nothing: the next
start puts them back (it waits up to 30 s for openrazer's daemon). Everything read back from that list is checked first: a
Razer zone gets a number from 1 to 100, a backlight a whole number up to its own maximum, and only names openrazer or the
kernel could have given.

The runs take turns on one worker thread, so the idle loop never waits for a daemon, and every D-Bus call has a 2 s limit.
Hooks of my own still work: each executable file in `~/.config/yggdrasil/idle.d` runs with `lights-off` or `lights-on`.

A laptop backlight named `vendor::kbd_backlight` (the usual name) is put back like any other, and a number in the list beyond
what the zone or backlight takes is never written.

## Tests

`cargo test` runs, besides the rest:

- **the made-up worlds**: the Rust code against a made-up openrazer daemon and logind on peer-to-peer D-Bus connections
  inside the test, with a scratch folder for `/sys/class/leds`; each step's calls, list and resulting brightness are
  checked: my desk (a keyboard at 75, a mouse at 0 with its logo at 75 and wheel at 40, a keypad, a mouse mat, a headset, a
  name D-Bus refuses, two laptop backlights), no daemon, a list left from an earlier session with a daemon that comes up
  late, a daemon that never comes, a hostile list, a `vendor::kbd_backlight` and numbers out of range.
- **property tests** on the list's parser: random bytes, non-numbers, huge values and bad names are never put back, and
  what the Rust code writes reads back the same.

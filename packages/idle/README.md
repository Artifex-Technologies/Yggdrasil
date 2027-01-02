# yggdrasil-idle

Yggdrasil's idle manager: it watches how long you have been away (Wayland `ext-idle-notify`) and, with `mode = act` in
`~/.config/yggdrasil/idle.conf`, dims, blacks out the screen, shows the screensaver, locks, turns the screen off and sleeps.
Settings > Power writes that file; the program picks up changes without a restart.
The screensaver is `yggdrasil-splash --screensaver`: the falling characters, or the scene that `scene` in the same file names
([packages/scenes](../scenes/README.md)).
A program that shows a video holds all of it off (a logind lock on `idle`); music in Yggdrasil's player only holds off
sleep, so the screen still goes dark and locks.

While the screen is dimmed the pointer is hidden as well. Only the compositor can do that, and a busy one may take seconds to answer,
so a thread of its own asks it (`src/pointer.rs`): the screen dims meanwhile.

## When something holds the sleep

While programs are updated, or another program holds sleep, logind refuses to suspend or hibernate. Then the computer stays
awake, locked as the sleep would have locked it, and the sleep is tried again every minute until it goes or somebody is back.
idle.log says it once. A closed lid does the same (`src/lid.rs`). A film is something else: it holds the screen and the lock too,
and a sleep it held back is not made up for when it ends, since somebody is likely still there.

While the last update left something to repair (docs/PANEL.md, "A restart while programs are updated"), the computer only
suspends where it would hibernate, since a hibernated one has to start again; idle.log says so. A closed lid's
suspend-then-hibernate is a plain suspend then: a laptop that stays closed for long can run its battery empty that way. When it
wakes with the battery at 5 % or less, or gets there before it slept, it hibernates all the same.

## The lock screen

In Yggdrasil's own session it answers logind's requests to lock (Win + L, `loginctl lock-session`, its own idle timer, and the
compositor when a session is locked with no lock screen left) by starting `yggdrasil-lock` (`src/lock.rs`). It runs one at a
time, starts it again when it ends without the password (five times a minute at most), and holds the computer's sleep back
until the lock screen is up. It asks the compositor first (`locker` on its control socket, through `yggdrasil-wm`): beside a
lock screen that is there already, another program's or one it had started before it was itself started again, it starts
none, and in a session that it finds locked with no lock screen it starts one at once. What happens in each case:
[docs/LOCKSCREEN.md](../../docs/LOCKSCREEN.md), Safety cases.

The lock screen runs in yggdrasil-idle's unit, which systemd makes from the autostart entry. The drop-in the package installs
for it (`yggdrasil-idle-autostart.conf`, which says why for each line) starts yggdrasil-idle again after a crash and never ends
a lock screen with it. The exit code tells the unit what to do: 0 when the compositor ended and 2 where yggdrasil-idle cannot
work (no Wayland display, or a compositor without `ext-idle-notify`) leave it ended, 1 has it started again as after a crash.
It then switches on the screens that the run before had switched off; the screensaver ends with the run that started it.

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
- **the lock screen's keeper** with a stand-in for `yggdrasil-lock`: one locker and one thread watching it, however often the
  lock is asked for; none beside a lock screen the compositor knows of; one that cannot run is not started over and over.
- **a session left locked** (`tests/lock_again.rs`): the headless compositor, yggdrasil-idle and the lock screen's test build
  with a stand-in logind on a bus of the test's own: a lock screen that dies is started again, and one that works outlives
  yggdrasil-idle, which starts none beside it when it is started again; a session found locked without one gets one at once; a
  crash leaves no screensaver and no dark screen; the exit codes. Skipped unless `YGGDRASIL_COMPOSITOR` and
  `YGGDRASIL_TEST_LOCK` name the two programs.
- **a compositor that does not answer** (`tests/lock_again.rs`): with a stand-in for its control socket that keeps silent for 5 s
  the screen dims on time all the same; and the pointer is hidden while it is dimmed and comes back.
- **the unit's drop-in** (`tests/units.rs`): the package's recipe installs it where systemd looks for it, and the unit that
  systemd's own generator makes from the recipe's autostart entry takes its settings (in systemd's test mode, which starts
  nothing). Skipped where systemd is missing.
- **property tests** on the list's parser: random bytes, non-numbers, huge values and bad names are never put back, and
  what the Rust code writes reads back the same.

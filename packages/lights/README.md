# Lighting (Rust): the colours and effects of RGB equipment

Two programs: the lighting service, which makes keyboard and mouse lights show what Settings chose, and a tool for a
Corsair Commander Pro's two LED channels.

## `yggdrasil-lights`: the lighting service

    yggdrasil-lights apply   once: every attached device is told what it should show, where that differs from what it shows
                             (an effect that is drawn is not: only `watch` draws)
    yggdrasil-lights plan    what `apply` would send now, one line each, and what `watch` would draw; nothing is sent
    yggdrasil-lights watch   apply, then again when a device is plugged in, OpenRazer's daemon starts, or the choice or the
                             desktop's accent colour changes, and draw the effects a device lacks (started with
                             Yggdrasil's session: /etc/xdg/autostart; under another desktop nothing of it starts by
                             itself)

What to show is Settings > Peripherals > Lighting's file, `~/.config/yggdrasil/lighting.conf` (read and written by
`yggdrasil_conf::lighting`). Without a file the lights take the desktop's accent colour (`appearance.conf`; Labyrinth's
purple until it is changed), one colour, full brightness, every device together:

    match_accent = 1          the accent colour from Appearance; 0: the colours below
    together = 1              one choice for every device; 0: the sections below, by device name
    effect = static           off | static | spectrum | breathing | wave | reactive | stars | ripple | flame
    colours = one             one | two | random: breathing and stars in two colours or random ones, a ripple in random ones,
                              a flame in two (its core the first colour, its tips the second)
    colour = #7c54d6
    colour2 = #36b8d6         the second colour (with colours = two); it stays mine while the first follows the accent
    brightness = 100
    speed = medium            slow | medium | fast, for reactive (how long a key stays lit) and stars
    direction = right         right | left: which way a wave runs
    recent = #7c54d6 #ff8800  the colours chosen last (Settings' swatches)
    [Razer Example Keyboard]
    effect = wave
    colour = #00ff00
    brightness = 60

- **Devices run their effects themselves**, so the service sends a change once and nothing runs until the next one: `watch`
  waits on the session bus (OpenRazer's `device_added`, and the daemon's name appearing) and on the settings and state
  folders (inotify), and polls nothing. Changes that follow each other within 1.2 s are one. The exception is an effect a
  device does not have, which is drawn (below).
- **Only differences are sent** (`plan::razer_changes`): a zone that already shows the effect, colour and brightness is left
  alone, so starting the service changes nothing on a device that is already right.
- **A device shows only what it can**: for an effect a zone does not offer it gets the nearest it has (one colour for
  breathing, reactive and stars; the spectrum, then one colour, for a wave; reactive, then one colour, for a ripple). Two
  colours or random ones go only to a zone that lists that form of the effect; another shows the effect in the first colour.
- **OpenRazer's calls**, as its daemon defines them (read from OpenRazer 3.12's source): `setReactive(r, g, b, speed)`,
  `setStarlightSingle(r, g, b, speed)`, `setStarlightDual(r, g, b, r2, g2, b2, speed)` and `setStarlightRandom(speed)` with
  speed 1 (fast) to 3 (slow); `setBreathSingle(r, g, b)`, `setBreathDual(r, g, b, r2, g2, b2)` and `setBreathRandom()`;
  `setWave(1 | 2)` (to the right, to the left); and the ripple, which sits on the interface `razer.device.lighting.custom`,
  not `.chroma`: `setRipple(r, g, b, 0.05)` and `setRippleRandomColour(0.05)` (the daemon draws the ripple itself, every
  0.05 s, from the keys it reads). Which form runs is read from `getEffect` (`breathDual`, `starlightRandom`, `rippleRandomColour` ...), the colours from
  `getEffectColors` (the first and the second). A speed or a direction that differs from what the device says
  (`getEffectSpeed`, `getWaveDir`) is a change; one it does not tell is sent.
- Razer devices are reached through OpenRazer's daemon on the session bus (`razer.rs`, the same code Settings uses for
  battery, DPI and polling rate). The daemon is never started from here; without it there is nothing to do.
- **Lights off while the screen is dimmed stay off.** The idle watch switches the lights off with a dimmed screen and
  remembers each brightness (`lights-off` in the state folder). While that record is there the service sends colours and
  effects but no brightness; the idle watch puts the brightness back when someone returns.
- **OpenRazer's own syncing of effects is turned off** (`syncEffects(false)`, in the running daemon only; its settings file
  is left alone) whenever the service applies. With it on, as the daemon starts by default, every call to one device is
  repeated on the others: a wave on the keyboard went to the mouse too when each device had its own choice, and a drawn
  frame's `setCustom` would throw the keyboard out of its own stars. "All devices together" in Settings does the syncing.
- Safe Mode starts no start-up programs, so the lights are left as they are there.

### Drawn effects

An effect a device lacks is drawn by `watch` (`draw.rs`), frame by frame, on a device that takes a whole frame of colours
(OpenRazer's custom matrix: it says its rows and columns, `getMatrixDimensions`):

| Effect | Keyboard (6 x 22 on mine) | Mouse (1 x 13 on mine) |
| --- | --- | --- |
| Flame | drawn: each column's flame rises and falls from the bottom row, the core the brightest | drawn: the row flickers like embers |
| Stars | its own (starlight) | drawn: each light comes and goes on its own clock, at the speed chosen |
| Breathing | its own | drawn: every light in and out once in 4 s |

- **Colours**: a flame in one colour goes from dark at its tips through the colour to paler in the core; in two, the second
  colour at the tips and the first in the core (yellow and red make a fire). Stars in two colours: each star in one of
  them; random: each star a colour of its own. Breathing in two: a breath in each by turns; random: a new colour each breath.
- **Only while it is wanted**: frames are made only while such an effect is chosen and the device is there, `draw::FPS` (15)
  a second; without either the drawing thread waits on its channel and wakes for nothing. A frame that is the same as the
  device's last one is not sent again. A device that refuses a frame (unplugged, the daemon gone) is no longer drawn until the
  next change, plug-in or daemon start.
- **Nothing while the lights are held off.** The idle watch's record (`lights-off` in the state folder) stops the drawing at
  once, and its removal starts it again (inotify on the state folder, no polling). This covers the dimmed, black and switched
  off screen and the screensaver, whenever the idle watch acts on them (Settings > Power) and "Keyboard and mouse lights off
  while dimmed" is on (the default). It also stops while the screen is locked, a lock by hand (Super+L) too: the service follows
  logind's LockedHint for the session (signals on the system bus, no polling), which the compositor sets as it locks and
  unlocks (YGG-227).
- **A frame** is OpenRazer's `setKeyRow` bytes (each row: its number, its first and last column, then red, green and blue for
  each light) followed by `setCustom`, as OpenRazer's own ripple sends each of its frames. Each frame is worked out from the
  time alone, so any moment's frame can be made again (the tests do).
- **When a drawing ends** (another effect chosen), its frames stop before anything else is sent, and the device's effect is
  sent again even if the device says it shows it: it showed the last frame meanwhile.
- **The cost**, measured on my desktop (16 threads) on 2026-12-01 with the ignored test `draw::tests::measure`
  (`cargo test --release measure -- --ignored --nocapture`): a flame on a 6 x 22 keyboard and a 1 x 13 mouse at once, for
  20 s, sent through the real calls to the stand-in daemon on a private connection (no bus, no device). Three runs:

  | | |
  | --- | --- |
  | one keyboard frame worked out | 9.7 to 13.4 µs |
  | frames sent | 30.1 a second (15 to each device) |
  | the drawing thread | 1.7 to 2.7 ms of processor time a second: 0.17 to 0.27 % of one core |
  | the whole test process, the stand-in daemon answering too | 5.7 to 9.0 ms a second: 0.57 to 0.9 % of one core |
  | no effect drawn, 5 s | 10 to 20 µs in all |

  The service spends between the first two lines' figures (its connection's own thread is in the second). OpenRazer's daemon
  spends its own share on each frame (it writes the frame to the kernel's driver, which sends it over USB); that is not in
  these figures.

## `yggdrasil-lights-cpro`: a built-in effect for a Commander Pro channel

    yggdrasil-lights-cpro [--dry-run] CHANNEL LEDS EFFECT [--colours RRGGBB[,RRGGBB]] [--speed fast|medium|slow] [--backward] [--brightness 0-100] [--leds ws2812b|ucs1903]

- `CHANNEL` is 1 or 2 (the LED ports), `LEDS` how many LEDs are on it (1 to 204).
- `EFFECT`: `off`, `static`, `pulse`, `shift`, `wave`, `visor`, `marquee`, `blink`, `sequential`, `rainbow`, `rainbow-wave`.
  An effect takes one or two colours of its own (none: random ones); the rainbows take none.
- `--leds` tells the device which LED chips the channel drives (iCUE does; a strip of the other kind than the device assumes
  stays dark). Not given, the device's own idea is left alone.
- The device plays the effect by itself and keeps it, also without power, until another is set.
- `--dry-run` prints the commands and opens nothing.
- Exit codes: 0 sent and nothing refused, 1 the device refused a command, 2 the request is not understood, 3 no Commander
  Pro, 4 the device could not be opened or written.

For a diagnosis:

    yggdrasil-lights-cpro read                        what the device answers about itself: its firmware's version and each
                                                      channel's LED groups, as raw bytes; changes nothing
    yggdrasil-lights-cpro flash CHANNEL LEDS RRGGBB   one live frame (the colours sent, as iCUE lights a channel, not an effect
                                                      the device stores); the device returns to its own effect by itself

It runs as root, because the Commander Pro's device node also sets the fan and pump speeds, so that node is not opened to
the session. The program builds the device's LED commands only (0x30 to 0x3b), and the one question about its firmware: nothing addresses
fans, pump or sensors.

## Beside the kernel's fan driver

The kernel's `corsair-cpro` driver (fans, temperatures) talks to the same device and cannot tell whose answer it reads: an
answer to a lighting command that arrives while it waits for its own is read as a successful zero, so a fan can show 0 RPM
for one reading. Lighting programs that stream frames to the device make that constant (the driver's author reproduced it).
So this is a handful of commands sent once per change, never a stream: only the device's built-in effects are offered, and
every command is sent exactly once (an answer that never comes went to the fan driver; the device did get the command).

## Tests

`cargo test`: which changes a choice makes for made-up devices (the accent colour or my own, together or each device, an
effect a zone lacks, two colours and random ones where a zone has them and one colour where it does not, nothing sent to a
device that is already right, which effects are drawn for which device and that a drawn device gets no effect of its own;
`plan.rs`), OpenRazer's answers read and its calls made against a stand-in daemon on a private bus (`razer.rs`: the frame
size, a frame and `setCustom`, the syncing turned off), the start in Yggdrasil's session and no other, by the unit systemd's
own generator makes of the recipe's entry (`tests/autostart.rs`), the drawn effects (`draw.rs`: a frame's bytes, breathing in and out
in each colour, stars that come and go at their speed in one, two and random colours, a flame hot at the bottom and
flickering, frames only while there is a job and the lights are not held off, a device that refuses dropped, frames
reaching the stand-in daemon); the lighting file's reading, writing and the colour codes are tested
in `packages/yggdrasil-conf` (`cargo test lighting`). For the Commander Pro: each command byte by byte and their order, every effect's number, name and colour count, the request's checks
(channels, LED counts, colours, options, anything else refused), finding the device by its USB ids in a made-up `/sys`, and
the exchange against a stand-in device (an answer taken by the fan driver, a refused command, each command sent once). No
test opens a real device.

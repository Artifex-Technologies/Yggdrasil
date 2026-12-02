# Lighting (Rust): the colours and effects of RGB equipment

Two programs: the lighting service, which makes keyboard and mouse lights show what Settings chose, and a tool for a
Corsair Commander Pro's two LED channels.

## `yggdrasil-lights`: the lighting service

    yggdrasil-lights apply   once: every attached device is told what it should show, where that differs from what it shows
    yggdrasil-lights plan    what `apply` would send now, one line each; nothing is sent
    yggdrasil-lights watch   apply, then again when a device is plugged in, OpenRazer's daemon starts, or the choice or the
                             desktop's accent colour changes (started with the session: /etc/xdg/autostart)

What to show is Settings > Peripherals > Lighting's file, `~/.config/yggdrasil/lighting.conf` (read and written by
`yggdrasil_conf::lighting`). Without a file the lights take the desktop's accent colour (`appearance.conf`; Labyrinth's
purple until it is changed), one colour, full brightness, every device together:

    match_accent = 1          the accent colour from Appearance; 0: the colours below
    together = 1              one choice for every device; 0: the sections below, by device name
    effect = static           off | static | spectrum | breathing | wave | reactive | stars | ripple
    colours = one             one | two | random: breathing and stars in two colours or random ones, a ripple in random ones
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
  waits on the session bus (OpenRazer's `device_added`, and the daemon's name appearing) and on the settings folder
  (inotify), and polls nothing. Changes that follow each other within 1.2 s are one.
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
  0.05 s, from the keys it reads). Until 2026-12-01 the ripple was looked for on `.chroma`, so a real keyboard never offered
  it. Which form runs is read from `getEffect` (`breathDual`, `starlightRandom`, `rippleRandomColour` ...), the colours from
  `getEffectColors` (the first and the second). A speed or a direction that differs from what the device says
  (`getEffectSpeed`, `getWaveDir`) is a change; one it does not tell is sent.
- Razer devices are reached through OpenRazer's daemon on the session bus (`razer.rs`, the same code Settings uses for
  battery, DPI and polling rate). The daemon is never started from here; without it there is nothing to do.
- **Lights off while the screen is dimmed stay off.** The idle watch switches the lights off with a dimmed screen and
  remembers each brightness (`lights-off` in the state folder). While that record is there the service sends colours and
  effects but no brightness; the idle watch puts the brightness back when someone returns.
- Safe Mode starts no start-up programs, so the lights are left as they are there.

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
device that is already right; `plan.rs`), OpenRazer's answers read and its calls made
against a stand-in daemon on a private bus (`razer.rs`); the lighting file's reading, writing and the colour codes are tested
in `packages/yggdrasil-conf` (`cargo test lighting`). For the Commander Pro: each command byte by byte and their order, every effect's number, name and colour count, the request's checks
(channels, LED counts, colours, options, anything else refused), finding the device by its USB ids in a made-up `/sys`, and
the exchange against a stand-in device (an answer taken by the fan driver, a refused command, each command sent once). No
test opens a real device.

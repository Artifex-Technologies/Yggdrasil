# Lighting (Rust): the colours and effects of RGB equipment

The first part of Yggdrasil's lighting: a Corsair Commander Pro's two LED channels.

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

`cargo test`: each command byte by byte and their order, every effect's number, name and colour count, the request's checks
(channels, LED counts, colours, options, anything else refused), finding the device by its USB ids in a made-up `/sys`, and
the exchange against a stand-in device (an answer taken by the fan driver, a refused command, each command sent once). No
test opens a real device.

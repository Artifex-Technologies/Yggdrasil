# Moving scenes made of characters (yggdrasil-scenes)

The screensaver's scenes: **Shore** (waves with foam that run up dark sand and back, seen from above), **Moon in the rain** (black and
white, the moon in a puddle, drops with rings) and **Northern lights** (curtains of light over a dark valley and a lake). Each is computed
for the moment it is asked for, from the time and a seed: no video, no loop, no seam, and a frame that is left out costs nothing.

- `Scene::new(kind, (cols, rows), cell, seed)` and `Scene::fill(seconds, &mut cells)`: each cell is a character of `RAMP`, its colour and the
  faint light on the ground behind it. The library draws nothing, reads no file, starts no thread and has no dependencies.
- `packages/lock/src/scenes.rs` draws them for `yggdrasil-splash --screensaver`: thirty pictures a second, only the characters that changed.
- `Kind::chosen` reads the choice (`scene = shore | moon | aurora`, else the falling characters) from `~/.config/yggdrasil/idle.conf`, which
  Settings > Power writes; `small` makes the small pictures there.
- With Reduce motion the screensaver shows one moment of the scene, and the next a minute later.

What the tests hold: every scene fills 16:9, 21:9 and upright screens; no jump between two pictures, also after days; no place is bright for
more than seven minutes on end (nothing marks the screen); the same moment is always the same picture.

A look at one, with the time that a picture takes: `cargo run --release --example view aurora 3440 1440 20 > /dev/null`.

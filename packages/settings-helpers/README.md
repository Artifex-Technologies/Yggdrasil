# Settings' on-demand helpers (Rust)

The helpers Settings starts when asked: their commands, arguments, JSON, files, exit codes and messages are what Settings
relies on.

| Helper | Installed as | For | Root |
| --- | --- | --- | --- |
| `account` | `/usr/lib/yggdrasil/account` | Settings > Users: list, groups, add, admin, remove, name, password, login, sudo, group | through pkexec (`list`, `groups`: no) |
| `bootscreen` | `/usr/lib/yggdrasil/bootscreen` | Appearance > Boot screen: get, set animation / messages / picture [FILE] | `set` through pkexec |
| `fontconf` | `/usr/lib/yggdrasil/fontconf` | Appearance > Fonts: `set SANS MONO`, the computer's font (the login screen's) | through pkexec |
| `start-picture` | `/usr/lib/yggdrasil/start-picture` | Appearance > Taskbar (or Top bar and dock): `set FILE`, a picture of one's own on the start button, or `reset` | no |
| `game-fix` | `/usr/lib/yggdrasil/game-fix` | Games > Game fixes: list [--json], apply, undo | no |
| `gpu-run` | `/usr/bin/yggdrasil-gpu-run` | Games: a program on a chosen graphics card (a Steam launch option) | no |
| `gpuunlock` | `/usr/lib/yggdrasil/gpuunlock` | Power > Graphics card unlock: status, arm, disarm, reenable, release, boot, verify, bench; `grub-entry` for `/etc/grub.d/41_gpu_unlock` | through pkexec and its two services (`status`, `bench`: no) |

Their checks: `account`'s names (1 to 31 of a-z 0-9 _ -, starting with a letter, not
reserved, not kept by the operating system), uid range, the caller's own account, logged-in accounts, the last administrator,
passwords only on chpasswd's standard input, the optional groups; `bootscreen`'s three plain picture formats (PNG, JPEG,
WebP: nothing that hands a file to another program) and its pixel limit; `gpu-run`'s card numbers and its exec (no shell, the PATH searched as
execvp does); `gpuunlock`'s exact identities (device,
board, VBIOS, driver series; no wildcards), its blockers (the module, its firmware, its start-up hook, a visible boot menu,
a full locked baseline of this card), the one-try entry copied only from one plain Linux entry, and rule 8 for an unlock.

Which boot loader the system starts through is told by one test, `src/loader.rs`: systemd-boot when `/etc/kernel/cmdline`
exists, GRUB otherwise ([CONTRACTS.md](../../docs/CONTRACTS.md), "systemd-boot installs"). On systemd-boot `bootscreen set`
puts `splash` in Yggdrasil's own drop-in, `/etc/cmdline.d/yggdrasil-bootscreen.conf`, and for the animation and the picture
`plymouth.ignore-serial-consoles` with it (comment lines and the words, written whole once Plymouth has taken the theme,
flushed to the disk, 0644; the folder made 0755 when missing; a switch rewrites it), before `mkinitcpio -P` builds the
unified kernel images with it, and `get` says `ready` only when `/etc/kernel/cmdline` or a `*.conf` under `/etc/cmdline.d`
(the files mkinitcpio builds the images from) has `splash` on a line that is not a comment. The second word is there for
firmware with a serial console (a BMC's or Intel AMT's console redirection, a virtual machine's serial port): systemd-stub
then adds `console=uart,... console=tty0` to a command line that has no `console=`, and plymouthd forces its text view as
soon as one of the kernel's consoles is a serial one (Plymouth's `src/libply-splash-core/ply-device-manager.c`,
`create_devices_from_terminals`); the word, which plymouthd reads from the kernel's command line (`src/daemon/plymouthd.c`,
`create_devices`), makes it manage the screen only, so the animation or the picture shows there, Plymouth's password prompt
for an encrypted disk with it, and nothing of Plymouth's reaches the serial console. The messages leave the word out and keep
the text view, on the serial console too. On GRUB only `splash` is added: no systemd-stub puts a console there.

On systemd-boot `gpuunlock` shows the state `systemd-boot` and refuses to arm; a state recorded before (a result, or an
arming an earlier version made there) comes first, with `arm_blocker` giving the reason, and cancelling such an arming
removes its entry.cfg. Neither helper opens a GRUB file nor runs grub-mkconfig on systemd-boot, even when the grub package
left `/etc/default/grub` behind.

`gpuunlock` runs as root. It runs no shell: every program by argv (modinfo, snapper, grub-mkconfig, systemctl, logger,
nvidia-smi, journalctl, nvcc and the benchmark it builds), with no standard input. Every file in its state folder is
written whole (a new file renamed over the old one) and never through a link. The grub.d fragment stays a few lines of sh
because grub-mkconfig runs with `set -e`: a fragment that fails stops a kernel update from writing the boot menu. It calls
`gpuunlock grub-entry` and always exits 0; the program checks entry.cfg (a plain file, not a link, UTF-8, one entry of ours,
one kernel line ending in the option for one PCI address, nothing that opens another entry, a final newline) and prints it
in one piece, or prints nothing.

An unexpected failure stops a helper with exit code 1 and one line on standard error. More of what they do:

- `account`: a name with a final newline is refused at once (exit code 2). The tools it runs get no standard input.
- `bootscreen`: your own picture is decoded and scaled here (one output row at a time with a Catmull-Rom filter, `shrink` in
  `src/bootscreen.rs`, so only the photo and the result are in memory). The systemd-boot drop-in is new (the script knew GRUB
  only); when the rebuild after it fails, the drop-in stays and the message says so. The picture theme's script
  (`PICTURE_SCRIPT`) is new too: the one the Python script wrote drew the picture and handed Plymouth no function for a
  password, a question or a message, and Plymouth's script plugin draws those only through such functions, so an encrypted
  disk asked for its password over the picture with no prompt on the screen. Now the prompt and the answer so far (one `*`
  per typed key and a cursor) show under the picture, and one message at a time at the bottom of the screen, in white with a
  black edge so they read on the picture too where a large one leaves no room under it. What they draw is kept under
  `global.`: a name first set inside one of those functions is the call's own and goes when it returns, its sprites off the
  screen with it. A system whose picture was set before keeps the old script until the picture is set again: `set picture`
  with no file (Settings' "Apply again") keeps the picture.png there and writes this version's script and theme file around
  it; with no picture set before it says "the picture was not found", as a missing file does.
- Text a tool prints that is not UTF-8 (lspci, vulkaninfo, loginctl, and gpuunlock's programs) is read with the bad bytes
  replaced.
- `gpuunlock`:
  - a JSON file with NaN or Infinity in it is not read: a state file is taken as missing, a benchmark result as "gave no
    result". Numbers beyond 64 bits are read as floats.
  - Ollama's port: one plain request, no proxy from the environment, no redirect followed, at most 1 MiB read, UTF-8 only
    (anyone may listen on that port when Ollama does not).
  - entry.cfg must be UTF-8 with no NUL for `grub-entry` to print it.
  - names in /sys/bus/pci/devices that are not UTF-8 are passed over (the kernel never makes them).

## Tests

`cargo test`: each helper's commands on made-up worlds (stand-ins for the system tools, scratch files), among them hostile
input for `account` (names, full names, passwords and caller ids built to slip past a check); `bootscreen set` on a GRUB
system (the files, the copy kept once and the programs run, as before) and on a systemd-boot one with the grub package's
file present (that file untouched, no grub-mkconfig, the drop-in's exact words for each choice, rewritten by every switch
between them, left as it was when Plymouth refuses the theme and kept when the rebuild fails, never written through a link),
and what `get` counts as `splash` there; the picture theme's script read as Plymouth's scanner reads it
(`src/bootscreen/script_tests.rs`: a function for each prompt and message, no sprite kept only by the call that made it, no
name of the top level, nor one kept under `global.`, set inside a function without `global.`, one `*` per typed key, the
prompt gone once Plymouth goes back to normal, one message at a time and only the hidden one taken away), its checker tried
on small scripts first; `gpuunlock` in every state, its blockers, arming and each way it is refused or put back (on
systemd-boot too, with GRUB's files untouched: a result recorded before, an earlier version's arming shown and cancelled),
Ollama's port, and the grub.d fragment's shapes of entry.cfg.

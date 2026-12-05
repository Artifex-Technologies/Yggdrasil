# Settings' on-demand helpers (Rust)

The helpers Settings starts when asked: their commands, arguments, JSON, files, exit codes and messages are what Settings
relies on.

| Helper | Installed as | For | Root |
| --- | --- | --- | --- |
| `account` | `/usr/lib/yggdrasil/account` | Settings > Users: list, groups, add, admin, remove, name, password, login, sudo, group | through pkexec (`list`, `groups`: no) |
| `bootscreen` | `/usr/lib/yggdrasil/bootscreen` | Appearance > Boot screen: get, set animation / messages / picture FILE | `set` through pkexec |
| `fontconf` | `/usr/lib/yggdrasil/fontconf` | Appearance > Fonts: `set SANS MONO`, the computer's font (the login screen's) | through pkexec |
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
  `src/bootscreen.rs`, so only the photo and the result are in memory).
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
input for `account` (names, full names, passwords and caller ids built to slip past a check); `gpuunlock` in every state,
its blockers, arming and each way it is refused or put back, Ollama's port, and the grub.d fragment's shapes of entry.cfg.

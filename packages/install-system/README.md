# yggdrasil-install-system (Rust)

The program behind Yggdrasil's installer window: it installs the operating system from its live medium (archiso) onto a disk.
Installed as `/usr/bin/yggdrasil-install-system` (package `yggdrasil-installer`), named by an OS's installer integration file
(`command = /usr/bin/yggdrasil-install-system`). It replaces the Python script of the same name, which I kept in
`packages/installer/helpers/python/install-system` for a rollback until 2026-11-15 (git has it; `parity/compare.py` takes it
from there), with the same interface:

- the plan as one JSON object on standard input (passwords never on a command line), `--check` (the plan only), `--disks`
  (the disks it could install onto, as JSON);
- since 2026-11-14 (Rust only, nothing the script did): `--prefetch`, the packages the install will download fetched
  beforehand while the window's choices are made (`src/prefetch.rs`; docs/INSTALLER.md), and the install taking them from
  there;
- since 2026-12-02 (Rust only): the files a package keeps in /boot that the system image lacks, copied from the live medium
  and checked against the package's record, for the packages the OS names (`boot_files_from_medium`; `src/boot_files.rs`;
  docs/INSTALLER.md);
- since 2026-12-04 (Rust only): an optional part not chosen never removes a package of the OS's base system, the list the OS
  names in `base_packages` (`src/catalog.rs`, `extras_plan`; docs/INSTALLER.md);
- since 2026-11-26 (Rust only): an encrypted disk's key slots, the key file's made first with luksFormat and the password's
  added before the copy, and since 2026-12-02 the password's slot is Argon2id (docs/INSTALLER.md, "The encrypted disk's key
  slots"), so `parity/compare.py`'s encrypted installs differ from the script there (its cryptsetup stand-in knows the
  script's calls);
- since 2026-12-04 (Rust only): Windows' NTFS partition shrunk to make room beside it (a hand-made layout's `shrink`:
  ntfsresize's dry run, the file system, then the partition's end), refused with the reason when Windows is hibernated, kept
  its disk for a fast start, was not shut down properly or marked it to be checked; and `--probe DISK`, the disk read as root
  for the window (each NTFS partition's state, a FAT's free space) (`src/ntfs.rs`; docs/INSTALLER.md);
- the same lines out (`STEP n N text`, `INFO`, `WARN`, `ERROR`, `DONE`) and exit codes (0 done, 2 a refused plan, 1 stopped
  or not root); since 2026-12-01 `STEP n N ms text` and `DONE ms` carry the milliseconds since the program started, and a
  `TIMING` line and `/var/log/yggdrasil-install-timing.json` in the new system say what each step took (`src/timing.rs`;
  docs/INSTALLER.md); since 2026-12-04 the new system also gets `/var/log/installer.log`, the lines it said up to `TIMING`;
- the same programs run with the same arguments in the same order (lsblk, wipefs, sfdisk, cryptsetup, mkfs.*, mount,
  unsquashfs, chroot ...), the same text on their standard input, and the same files written into the new system (fstab,
  hostname, hosts, locale.gen, locale.conf, vconsole.conf, the X11 keyboard, localtime, the sudoers drop-in, the start-up
  image's encryption settings, GRUB's settings, mimeapps.list, the dock, the first-login list).

docs/INSTALLER.md describes the plan, the steps and the contract with the window.

| File | What |
| --- | --- |
| `src/pyjson.rs` | the plan read as Python's json read it (whole numbers of any size, NaN, a key given twice), and written back as json.dumps and str() wrote it |
| `src/plan.rs` | the checks, every message as the script had it |
| `src/conf.rs` | the integration file and os-release, and the OS's values |
| `src/disks.rs` | `--disks` and the check of the chosen disk (lsblk), free space |
| `src/catalog.rs` | the browsers, optional parts and components lists |
| `src/install.rs` | the steps |
| `src/prefetch.rs` | `--prefetch`, and the install's use of what it fetched (tests: `tests/prefetch.rs`) |
| `src/timing.rs` | the install's clock: the milliseconds on the `STEP` lines and the timing record |
| `src/boot_files.rs` | `boot_files_from_medium`: a package's files in /boot from the live medium, checked against its record (pacman's mtree) as `pacman -Qkk` checks them (tests: the module's own and `tests/install.rs`) |
| `src/medium.rs` | `--check-medium`: the medium's image read and checked while the pages are answered, and the install's refusal of a damaged one (tests: `tests/medium.rs`) |
| `src/unattended.rs`, `units/` | `--unattended`, for virtual-machine tests only: the plan from a drive of its own (tests: `tests/unattended.rs`) |
| `src/secure_boot.rs` | Secure Boot's state from the firmware's variables (efivarfs), said at the end of step 1; only reported |
| `src/esp.rs` | the EFI partition's room: the free space on a kept one's FAT (counted in its FAT, as root), checked against what the install writes there; the window checks the same |
| `src/ntfs.rs` | Windows' NTFS partition: what it can give (ntfsresize --info, with 20 GB or a tenth kept free), whether Windows left it in use (its hibernation file and journal read as libntfs-3g reads them), `--probe`, and the shrink (tests: the module's own, `tests/install.rs`, and `tests/ntfs_images.rs` with the real ntfsprogs on image files) |
| `src/sys.rs` | running programs, the clock; the tests put a made-up computer in its place |

## Fixed in both

Before the port the script's checks were made whole, in the script as well (so the two can be compared value for value); each
of these let a plan through that the window never sends:

- names, language and keyboard with a final line break ("ada\n" passed, then useradd refused it after the disk was erased);
- a password with a line break (chpasswd reads one "login:password" per line: the rest could set root's password) or a NUL;
- a list as a password (its length passed the 8-character check), numbers or null where text belongs (tracebacks);
- `true` as a partition number (counted as partition 1, given to sfdisk as "True"), a number as a new partition's id (the
  install stopped after making the partition), `"new_table": "false"` (text is true: every partition erased);
- an absolute time zone, text that is not Unicode, a plan nested deeper than the stack;
- the OS's lists: an entry with a non-text id or a field of the wrong kind stopped the install;
- an absolute resolv.conf link with `..` in it could lead outside the new system.

A number given twice in `delete` is deleted once, and the partitions to delete are checked in order (a set's order decided which
problem was named first).

The live system's /dev and /run/udev are bound into the new system one way only in one call (`mount --rbind --make-rslave`):
before, the bind and `--make-rslave` were two calls, and had the second failed, the cleanup's `umount -R` of the new system
would have unmounted the live system's own /dev/pts, /dev/shm ... through the shared bind. The cleanup now also makes every
mount under the new system a slave (`mount --make-rslave TARGET`) before `umount -R`, once anything of the live system was
bound in, and unmounts nothing when that fails (the new system then stays mounted until the restart, with a WARN line when
the install itself went through). A test makes each of the install's calls fail in turn, with that cleanup call failing or
not, and checks that `umount -R` never follows a bind without a slave first; `parity/bind-check.sh` checks with this
computer's own mount(8), on tmpfs folders in a throwaway namespace, that a plain `--rbind` then `umount -R` does unmount the
"live" submounts and that both ways above keep them.

## What is not 1:1

- Where the script stopped with a traceback (outside the install: `--disks` when lsblk fails or prints something else than it
  expected, a `min_size_gb` int() cannot read), this one stops with exit code 1 and one line on standard error. Inside the
  install both say `ERROR unexpected: ...` and unmount.
- After `unexpected:`, the words for output that is not JSON from lsblk or sfdisk are my own (json's name a line and column;
  the real programs always print JSON), and for output of unsquashfs that is not UTF-8 the position counts from the line (the
  script's from its 8 KB read).
- Whole numbers beyond 10^30 are worked with as 10^30 (their text is kept for messages): no disk is that big.
- The OS's own lists with a lone surrogate or more than 512 levels are read as no list (the script would have read them).
- A new partition's name from sfdisk that is not text stops the install when it is read, not when it is first used.

## What is compared only at the level of the commands

Nothing here runs a real disk tool. What a command does to a real disk (partitioning, LUKS, file systems, GRUB on the
firmware) is compared as the exact command, arguments and standard input both programs run; that those commands install a
working system I check in a virtual machine (docs/INSTALLER.md).

## Why Rust: measured

Measured on 2026-11-11 with `tools/bench-port.py` against the Python script from git (`a234048`, the commit before the port),
on the parity script's made-up computer: the refused plan with no sandbox, the rest in the parity script's namespace sandbox,
with tiny shell stand-ins with canned answers (so that the program is timed, not a Python stand-in), on my desktop (16
threads). Method and every case: [docs/PORT_NUMBERS.md](../../docs/PORT_NUMBERS.md).

| Metric | Python | Rust | Change |
| --- | --- | --- | --- |
| a refused plan, wall time | 36.0 ms | 0.93 ms | −97 %, 35.0 ms faster |
| `--check` (browsers and optional parts), wall time | 35.6 ms | 0.72 ms | −98 %, 34.9 ms faster |
| `--disks` (four made-up disks), wall time | 44.4 ms | 8.73 ms | −80 %, 35.6 ms faster |
| a whole install with stand-ins, CPU time | 106 ms | 62.4 ms | −41 %, 43.9 ms less |
| a whole install, wall time (1 s of it is udevadm settle's wait) | 1100 ms | 1057 ms | −4 % |
| peak memory | 17.2–18.3 MB | 3.6–4.5 MB | −75 to −80 % |
| on disk | 56 KB script (+ Python, 75 MB) | 736 KB | +680 KB; the installer package no longer needs Python |

Where it is not better: on disk it is bigger than the script (which needed Python); and on a real computer the install's
time is unsquashfs, mkinitcpio and GRUB, so the 40 ms are nothing there. In `--disks` and the whole install most of the
Rust program's time is the stand-ins themselves (5 and about 60 shell processes), and its peak memory may be one of them.

What the port is for is the rest:

- The bugs above, fixed in both, of which the worst let a hand-written plan erase every partition on the chosen disk
  (`"new_table": "false"`) or set root's password through chpasswd, and the bind of the live /dev, which could have
  unmounted the live system's own /dev/pts and /dev/shm.
- Parity (parity/compare.py, final build): 9/9 `--disks`, 22/22 `--check`, 119/119 installs (whole disk and manual,
  encrypted or not, every file system, browsers, optional parts, languages, keyboards, a failure at each step), 3000/3000
  random plans, 120/120 random whole installs, 1171/1171 plans from the fuzzer's corpus; with the earlier runs, 10,000
  random plans and 300 random whole installs, all the same.
- Tests: the script's tests carried over; installs on a made-up computer in the test itself; where the passwords go; each
  call of an install failing in turn (the live /dev); property tests with random plans (80,000 passed: no panic, a refused
  plan runs nothing, no disk tool is given anything but the chosen disk, its partitions and the mapper, with Windows on a
  second disk beside it); a fuzz target (13 million plans in 5 minutes, no failure).

## Tests and parity

`cargo test`: the script's tests carried over, the install on a made-up computer in the test itself (tests/fake; nothing is
started), where the passwords go (only chpasswd's and cryptsetup's standard input), and property tests with random plans: the
checks never panic, a refused plan runs no program, and no plan makes a disk tool name anything but the chosen disk, its
partitions and the mapper (with Windows on another disk beside it). `PROPTEST_CASES=20000 cargo test --release` for more.

An OS checks its own files with the same made-up computer: `YGGDRASIL_INSTALL_OS_CONF=<its installer integration file>
YGGDRASIL_INSTALL_OS_ROOT=<its system image's root, where the lists it names are found> cargo test --test install an_os_s_`
runs four tests on them (without both variables they pass at once):

- `an_os_s_own_lists_never_take_its_base_system`: every optional part left off with all of their packages and the whole
  `base_packages` list installed; fails if a base package is removed;
- `an_os_s_settings_make_its_install`: its name, system image, target and encrypted system's name follow the integration
  file and the image's os-release; its `reserved_logins` and the live medium's own account (the image's sysusers.d) are
  refused; an encrypted install writes GRUB's name and kernel options and gives the new account its `groups`;
- `an_os_s_browsers_are_offered_and_chosen_as_listed`: every browser on its list is read, has packages or a Flathub app and
  a launcher; what choosing each one removes and installs; the plan's checks; an install with each one chosen sets it in the
  image's own mimeapps.list and dock and leaves the rest of them as they were;
- `an_os_s_optional_parts_are_offered_and_planned_as_listed`: every part and component is read, each part's components exist
  and install something; for each part chosen alone or left off alone, on a medium with all of them or none, what is kept,
  left for the first login and removed (never a package a chosen part needs or the base system has); the plan's checks; an
  install with every part chosen and none on the medium writes the first-login list.

Labyrinth OS's tests/test_install_system.py runs them with its own files.

`parity/compare.py` runs this program and the script on the same made-up computers, each in a user and mount namespace of its
own (`unshare -rm`, `parity/sandbox.sh`): /dev is an empty tmpfs, /mnt, /run and /sys/firmware are tmpfs, and every program
they run is a stand-in (`parity/fake.py`) that writes down its arguments and answers from a made-up computer with disks such as
/dev/vdz. Exit code, output, every call with its standard input, the files left behind and the made-up computer's state must
be the same; the plan's passwords must appear nowhere but on chpasswd's and cryptsetup's standard input.

    cargo build --release && python3 parity/compare.py [--fuzz 2000] [--fuzz-install 60] [--seed N] [--only TEXT] [-v] [--show]

`fuzz/` is a cargo-fuzz target for the plan (`cargo +nightly fuzz run plan`): any bytes, read, checked and given to the whole
program on a computer that runs nothing. Without cargo-fuzz it builds with stable Rust and libFuzzer's flags:

    cd fuzz && RUSTFLAGS="-Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4 -Cllvm-args=-sanitizer-coverage-inline-8bit-counters \
      -Cllvm-args=-sanitizer-coverage-pc-table -Cllvm-args=-sanitizer-coverage-trace-compares --cfg fuzzing -Cdebug-assertions -Coverflow-checks" \
      cargo build --release --target x86_64-unknown-linux-gnu --target-dir /tmp/fuzz-target
    /tmp/fuzz-target/x86_64-unknown-linux-gnu/release/plan -max_total_time=300 CORPUS_FOLDER

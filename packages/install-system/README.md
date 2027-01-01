# yggdrasil-install-system (Rust)

The program behind Yggdrasil's installer window: it installs the operating system from its live medium (archiso) onto a disk.
Installed as `/usr/bin/yggdrasil-install-system` (package `yggdrasil-installer`), named by an OS's installer integration file
(`command = /usr/bin/yggdrasil-install-system`). Its interface:

- the plan as one JSON object on standard input (passwords never on a command line), `--check` (the plan only), `--disks`
  (the disks it could install onto, as JSON), `--probe DISK` (the disk read as root for the window: each NTFS partition's
  state, a FAT's free space), `--check-medium` and `--prefetch` (below);
- the lines it prints (`STEP n N ms text`, `PROGRESS n P text`, `INFO`, `WARN`, `SAID`, `ERROR`, `DONE ms`, a `TIMING` line) and its
  exit codes (0 done, 2 a refused plan, 1 stopped or not root); the milliseconds count from the program's start, and the new system gets
  `/var/log/yggdrasil-install-timing.json` (what each step took) and `/var/log/installer.log` (the lines it said up to
  `TIMING`);
- `--prefetch`: the packages the install will download, fetched beforehand while the window's choices are made, and the
  install taking them from there;
- the files a package keeps in /boot that the system image lacks, copied from the live medium and checked against the
  package's record, for the packages the OS names (`boot_files_from_medium`);
- the boot loader the OS names (`boot_loader`): GRUB, or systemd-boot with unified kernel images, its command line in
  `/etc/kernel/cmdline` and `/boot` on the EFI partition or on a boot partition (XBOOTLDR) beside it (docs/INSTALLER.md,
  "On systemd-boot");
- Secure Boot set up for an OS that asks (`secure_boot = yes`): its own keys, everything the firmware starts signed (on GRUB a
  GRUB built for it, the kernels and memtest; on systemd-boot its program, signed from / to / and then copied, while the OS
  signs the unified kernel images and memtest; never a bare kernel), all of it looked at after the OS's last checks, and the
  keys enrolled once at the new system's first start by
  `--secure-boot-enroll` (docs/INSTALLER.md, "Secure Boot");
- an optional part not chosen never removes a package of the OS's base system (the list the OS names in `base_packages`);
- an encrypted disk's key slots: the key file's made first with luksFormat and the password's (Argon2id) added before the
  copy; on systemd-boot the key file of / never goes into the new system (`/etc/crypttab` names the disk for the start-up image)
  and its slot is removed at the end of step 9, so the password's is the only one there (docs/INSTALLER.md, "The encrypted disk's
  key slots"); the other partitions keep theirs, in `/etc/cryptsetup-keys.d` on the encrypted / ("The other encrypted partitions");
- Windows' NTFS partition shrunk to make room beside it (a hand-made layout's `shrink`: ntfsresize's dry run, the file
  system, then the partition's end), refused with the reason when Windows is hibernated, kept its disk for a fast start, was
  not shut down properly or marked it to be checked.

docs/INSTALLER.md describes the plan, the steps and the contract with the window.

| File | What |
| --- | --- |
| `src/pyjson.rs` | the plan's JSON reader and writer (whole numbers of any size, NaN, a key given twice) |
| `src/plan.rs` | the plan's checks and their messages |
| `src/conf.rs` | the integration file and os-release, and the OS's values |
| `src/disks.rs` | `--disks` and the check of the chosen disk (lsblk), free space |
| `src/catalog.rs` | the browsers, optional parts and components lists |
| `src/install.rs` | the steps, and where each partition is mounted for the OS's boot loader (`Layout`) |
| `src/systemd_boot.rs` | for an OS on systemd-boot: `/etc/kernel/cmdline`, the presets' check, `bootctl install` or a kept EFI partition's files, loader.conf and the update unit (tests: the module's own and `tests/install.rs`) |
| `src/prefetch.rs` | `--prefetch`, and the install's use of what it fetched (tests: `tests/prefetch.rs`) |
| `src/progress.rs` | how far step 8 is: the `PROGRESS` lines, from what pacman and flatpak print into a pipe, and in their silences (tests: the module's own and `tests/install.rs`) |
| `src/failure.rs` | why a download of step 8 failed, from what pacman and flatpak said: the sentence for the person and the program's own last lines for the log (tests: the module's own and `tests/install.rs`) |
| `src/timing.rs` | the install's clock: the milliseconds on the `STEP` lines and the timing record |
| `src/boot_files.rs` | `boot_files_from_medium`: a package's files in /boot from the live medium, checked against its record (pacman's mtree) as `pacman -Qkk` checks them (tests: the module's own and `tests/install.rs`) |
| `src/medium.rs` | `--check-medium`: the medium's image read and checked while the pages are answered, and the install's refusal of a damaged one (tests: `tests/medium.rs`) |
| `src/unattended.rs`, `units/yggdrasil-install-unattended.service` | `--unattended`, for virtual-machine tests only: the plan from a drive of its own (tests: `tests/unattended.rs`) |
| `units/yggdrasil-secure-boot-enroll.service` | the installed system's one-time enrollment of the Secure Boot keys (`--secure-boot-enroll`), enabled by the install only when everything is signed |
| `src/secure_boot.rs` | for an OS with `secure_boot = yes`: the decision (from Secure Boot's state, which is yggdrasil-conf's `secure_boot`, also said at the end of step 1), GRUB's options, GRUB's files to sign and systemd-boot's one, everything a start on systemd-boot may start, the marker, sbctl's check and the first start's enrollment (`--secure-boot-enroll`; tests: the module's own and `tests/secure_boot.rs`) |
| `src/esp.rs` | the EFI partition's room: the free space on a kept one's FAT (counted in its FAT, as root), checked against what the install writes there, and the size of a partition that holds `/boot` on systemd-boot; the window checks the same |
| `src/ntfs.rs` | Windows' NTFS partition: what it can give (ntfsresize --info, with 20 GB or a tenth kept free), whether Windows left it in use (its hibernation file and journal read as libntfs-3g reads them), `--probe`, and the shrink (tests: the module's own, `tests/install.rs`, and `tests/ntfs_images.rs` with the real ntfsprogs on image files) |
| `src/lock.rs` | one install at a time: the lock it holds for its whole run, and the window's look at it (tests: the module's own and `tests/install.rs`) |
| `src/sys.rs` | running programs, the clock, its output (to the journal once the window is gone); the tests put a made-up computer in its place |

## What a plan is refused for

Each of these is refused, though the window never sends it:

- names, language and keyboard with a final line break (useradd would refuse it after the disk was erased);
- a password with a line break (chpasswd reads one "login:password" per line: the rest could set root's password) or a NUL;
- a list as a password, numbers or null where text belongs;
- `true` as a partition number, a number as a new partition's id, `"new_table": "false"` (text where a yes or no belongs);
- an absolute time zone, text that is not Unicode, a plan nested deeper than the stack;
- the OS's lists: an entry with a non-text id or a field of the wrong kind;
- an absolute resolv.conf link with `..` in it (it could lead outside the new system).

A number given twice in `delete` is deleted once, and the partitions to delete are checked in order.

The live system's /dev and /run/udev are bound into the new system one way only in one call (`mount --rbind --make-rslave`),
so the cleanup's `umount -R` of the new system can never unmount the live system's own /dev/pts, /dev/shm ... through a
shared bind. The cleanup now also makes every
mount under the new system a slave (`mount --make-rslave TARGET`) before `umount -R`, once anything of the live system was
bound in, and unmounts nothing when that fails (the new system's mounts then go when the install ends, its own mount
namespace with them, and a WARN line says when its encryption stays open). A test makes each of the install's calls fail in turn, with that cleanup call failing or
not, and checks that `umount -R` never follows a bind without a slave first.

The install makes every mount of the new system in a mount namespace of its own (after step 1's checks, before anything on
the disk changes: `unshare(CLONE_NEWNS)`, then every mount in it a slave of the live system's), which the programs it starts
share and nothing else sees. The live system's sandboxed services copy the live system's mounts whenever one starts, and
until YGG-468 they got the new system's too: after the cleanup unmounted it, about 30 of their processes still held it, and
one that started during the install kept the encryption open, so a hard power-off soon after DONE could lose the install's
last writes. Without that namespace the install stops at step 1. The cleanup first writes the new system's own file systems
to the disks (`sync -f`, nothing else of the live system's), and says a WARN line when an encryption the install opened
cannot be closed, after a stop too. Tests: `the_install_mounts_in_a_namespace_of_its_own`,
`no_namespace_of_its_own_stops_before_the_disk_changes`, `an_encryption_left_open_is_said`.

## Known limitations

- Outside the install (`--disks` when lsblk fails or prints something unexpected, a `min_size_gb` it cannot read) it stops
  with exit code 1 and one line on standard error; inside the install it says `ERROR unexpected: ...` and unmounts.
- Whole numbers beyond 10^30 are worked with as 10^30 (their text is kept for messages): no disk is that big.
- The OS's own lists with a lone surrogate or more than 512 levels are read as no list.
- On systemd-boot an encrypted disk needs start-up images built with systemd and sd-encrypt:
  refused before anything changes when the medium's mkinitcpio.conf has no systemd hook, and stopped before the first image
  is built when the new system's settings (its drop-ins, its presets) leave either out.
- Nothing in the tests runs a real disk tool: what partitioning, LUKS, file systems and the boot loader do to a real disk is checked as
  the exact commands, arguments and standard input; that they install a working system I check in a virtual machine
  (docs/INSTALLER.md).

## Tests

`cargo test`: the plan's checks, the install on a made-up computer in the test itself (tests/fake; nothing is
started), where the passwords go (only chpasswd's and cryptsetup's standard input), and property tests with random plans: the
checks never panic, a refused plan runs no program, and no plan makes a disk tool name anything but the chosen disks, their
partitions and the mapper (with Windows on another disk beside it). `PROPTEST_CASES=20000 cargo test --release` for more.

An OS checks its own files with the same made-up computer: `YGGDRASIL_INSTALL_OS_CONF=<its installer integration file>
YGGDRASIL_INSTALL_OS_ROOT=<its system image's root, where the lists it names are found> cargo test --test install an_os_s_`
runs four tests on them (without both variables they pass at once):

- `an_os_s_own_lists_never_take_its_base_system`: every optional part left off with all of their packages and the whole
  `base_packages` list installed; fails if a base package is removed;
- `an_os_s_settings_make_its_install`: its name, system image, target and encrypted system's name follow the integration
  file and the image's os-release; its `reserved_logins` and the live medium's own account (the image's sysusers.d) are
  refused; an encrypted install gives the new account its `groups` and starts the kernel with its `kernel_options`: on GRUB
  it writes GRUB's name and opens the disk under it, on systemd-boot (`boot_loader`) its `/etc/kernel/cmdline` starts with
  them and names / by that name, its `/etc/crypttab` has the disk's line, and its loader.conf names the OS's images;
- `an_os_s_browsers_are_offered_and_chosen_as_listed`: every browser on its list is read, has packages or a Flathub app and
  a launcher; what choosing each one removes and installs; the plan's checks; an install with each one chosen sets it in the
  image's own mimeapps.list and dock and leaves the rest of them as they were;
- `an_os_s_optional_parts_are_offered_and_planned_as_listed`: every part and component is read, each part's components exist
  and install something; for each part chosen alone or left off alone, on a medium with all of them or none, what is kept,
  left for the first login and removed (never a package a chosen part needs or the base system has); the plan's checks; an
  install with every part chosen and none on the medium writes the first-login list.

Labyrinth OS's tests/test_install_system.py runs them with its own files.

`fuzz/` is a cargo-fuzz target for the plan (`cargo +nightly fuzz run plan`): any bytes, read, checked and given to the whole
program on a computer that runs nothing. Without cargo-fuzz it builds with stable Rust and libFuzzer's flags:

    cd fuzz && RUSTFLAGS="-Cpasses=sancov-module -Cllvm-args=-sanitizer-coverage-level=4 -Cllvm-args=-sanitizer-coverage-inline-8bit-counters \
      -Cllvm-args=-sanitizer-coverage-pc-table -Cllvm-args=-sanitizer-coverage-trace-compares --cfg fuzzing -Cdebug-assertions -Coverflow-checks" \
      cargo build --release --target x86_64-unknown-linux-gnu --target-dir /tmp/fuzz-target
    /tmp/fuzz-target/x86_64-unknown-linux-gnu/release/plan -max_total_time=300 CORPUS_FOLDER

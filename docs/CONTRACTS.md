# Contracts

What other projects may rely on from Yggdrasil, and what Yggdrasil relies on from them. One section per contract. Changing
one of these means changing its users in the same push, or keeping the old shape working.

## Provided by Yggdrasil

### Integration files (`/usr/share/yggdrasil/integrations/*.conf`, `/etc/yggdrasil/integrations/*.conf`)

How an operating system plugs into the desktop: `key = value` lines, one file per integration, kinds `assistant`, `packages`,
`security`, `bar-item`, `apps`, `branding`, `installer`, `settings-page`, `report`, `recovery`. Unknown keys are ignored, so an older
Yggdrasil accepts newer files. The full shape: [INTEGRATIONS.md](INTEGRATIONS.md).
Used by: Labyrinth OS (Sarina's `assistant` file, its installer, branding, package backend, where reports go), LykanOS (its installer, Sarina),
Heimdall (`security`), Limbo (`apps`), the bar add-ons in this repository (`bar-item`).

The `bar-item` with the id `screen-sharing` is a sign: the panel shows it with its own picture and in red whatever its file says
but `"state": "off"`, and `~/.config/yggdrasil/bar-hidden` does not count for it ([INTEGRATIONS.md](INTEGRATIONS.md), "The screen
sharing item"). An older Yggdrasil treats it like any other add-on. Used by: yggdrasil-portal.

The installer integration's `graphics` names a program of the OS that writes a line for each graphics chip with the driver it will
get, and `NOTE:` lines ([INSTALLER.md](INSTALLER.md)). An older Yggdrasil ignores the key. Used by: Labyrinth OS
(`labyrinth-hardware-setup --named`).

The installer integration's `extras` file (its optional parts, also the device list the installed system offers from:
[INSTALLER.md](INSTALLER.md), packages/device-offers) ticks an entry by `chosen_if_exists`, `chosen_if_usb` (+ `usb_kind`) and
`chosen_if_machine`. `chosen_if_machine` may be a list of rules of which any one will do, and a rule may say
`present` (a path that must exist) beside `absent`; one rule as an object works as before. An older Yggdrasil ticks nothing
by a list. Used by: Labyrinth OS's `installer-extras.json` (its `firmware-updates` entry: a laptop, or a Thunderbolt
controller). An entry may also say `chosen_if_cmdline`, a word on the live system's kernel command line
(`/proc/cmdline`, whole words) that ticks it in the installer; the installed system's device offers ignore it. An older
Yggdrasil ticks nothing by it. Used by: Labyrinth OS's `accessibility` entry (`accessibility=on`, its boot entry with speech).
`chosen_if_language`, a list of language codes, ticks an entry in the installer while the language or the keyboard chosen there is
one of them; the device offers and an older Yggdrasil ignore it. Used by: Labyrinth OS's `east-asian-fonts` entry.
An entry may say what it `needs` to be of any use, a list of words that must all hold: `secure-boot` (in the installer: this
install is going to set Secure Boot up, as decided before the boot loader is installed, and a set-up that fails after that does not
take the part out again; on the installed system: Secure Boot is on, no matter whose keys the firmware holds, or the firmware
holds the key that the install signed with and it has only to be switched on)
and `encryption` (the system disk is encrypted). Where one does not hold, the installer does not show the entry, its install program
does not install it, and the device offers do not offer it. A word that is not known, or anything but a list of words, never holds.
An older Yggdrasil ignores the key and offers the entry everywhere, so a package whose list uses it has to depend on a
Yggdrasil that knows it. Used by: Labyrinth OS's `fingerprint` entry.

A component with the id `east-asian-fonts` in the packages integration's `components` file is a font for Japanese, Chinese and
Korean: Settings > Appearance > Fonts offers it by the name and description it has there, and removes it again. A
system without that id shows no such line. Used by: Labyrinth OS's `components.json`.

The installer integration may say `boot_files_from_medium`, package names: the files each keeps in /boot that
the system image lacks (mkarchiso empties its /boot) are copied from the same path on the live medium (archiso's
`/run/archiso/bootmnt`) before the boot menu is written, and kept only when they are what the package's record says
([INSTALLER.md](INSTALLER.md)). An older Yggdrasil ignores the key: the package stays without those files until its next
update. Used by: Labyrinth OS's installer integration (`memtest86+-efi`, so the boot menu's memory tester is there from the
first start).

The installer integration may say `secure_boot = yes`: where the computer is in setup mode (and, on GRUB, has a TPM 2.0), the install makes the
keys with `sbctl` (the OS's image carries it, no sbctl keys in `/var/lib/sbctl/keys` and no sbctl configuration of its own, and there is no other
system's boot loader on the EFI partition), signs everything the firmware starts, and enrolls the keys, Microsoft's too, once at the installed system's first
start ([INSTALLER.md](INSTALLER.md), "Secure Boot"). On GRUB it builds GRUB with `--disable-shim-lock --modules=tpm` for each copy it
writes (an EFI partition kept as it was gets one) and signs GRUB's files, the kernels and memtest. A program of the OS that installs
GRUB again (a rescue) gives it the same two options whenever the system has sbctl keys, and signs what it writes. On systemd-boot it
signs systemd-boot's program, and the OS's `finish` program signs the images and memtest with the same keys ("systemd-boot
installs", below). On both the installer looks after that program whether everything is signed; Secure Boot is not set up
otherwise. An older Yggdrasil ignores the key and installs as it did. Used by: Labyrinth OS's installer integration.

The installer integration may say `boot_loader = systemd-boot`: the install then starts the system through systemd-boot and
unified kernel images, keeping the contract below ("systemd-boot installs"); any other value, or none, is GRUB, as before.
An older Yggdrasil ignores the key and installs GRUB, so an OS that names it ships with a Yggdrasil that has it. On
systemd-boot an encrypted disk needs start-up images built with systemd (the image's mkinitcpio.conf names the `systemd`
hook; otherwise the plan is refused before anything changes), and what the OS's clean-up and drop-ins leave must keep the
`systemd` and `sd-encrypt` hooks in every image ("systemd-boot installs", below). Used by: Labyrinth OS's installer
integration (LykanOS's names no boot loader and installs GRUB).

The installer integration may say `on_root`, mount points (`/home`, `/var`, `/srv` or `/opt`, a space between) that must stay part of /: "Choose
partitions" does not list them, and the install program refuses a plan that gives one of them a partition. It is for an OS whose snapshots of / have to
hold them: when `/var` or `/opt` lies elsewhere, going back to an older / leaves the newer package database or programs beside it. An older Yggdrasil
ignores the key and offers them. Used by: Labyrinth OS's installer integration (`/var /opt`: its older versions in the boot menu also have their
start-up images in `/var`).

A packages integration may say `joined`, a command that prints the packages that are part of the operating system, that this
system does not have and that an update shall bring: one name a line, exit code 0; any other exit code means it could not tell,
and nothing counts. It runs as the signed-in user and changes nothing. It leaves out what must stay away: what was removed on
this system, also when it would come back because another package needs it, and what `/etc/pacman.conf` ignores. Agora lists what
it prints on its Updates page and installs it with a full update, after the repositories' packages; Settings > General >
Software update says that it waits when there is no update ([INTEGRATIONS.md](INTEGRATIONS.md), "packages"). The key is read from the first `packages` file
that has it, so it may come in a file of its own. An older Yggdrasil ignores the key: its updates bring nothing new. Used by:
Labyrinth OS (`labyrinth-tools.conf`, with `labyrinth-apps joined`, both of its `labyrinth-tools` package).

For whoever undoes an update: a press of Agora's Update all is one update. When its first part changed something, the install of
what joined runs with `SNAP_PAC_SKIP=y`, so no snapshot is taken between the two, and the one from before the update is also from
before the new packages. The word is snap-pac's; `labyrinth-snapshot`, which takes the snapshots on Labyrinth OS, knows it too. When there was nothing to update, that install has snapshots of its own, as any install
has, and so has each install of an app from the AUR, which comes last. Used by: Labyrinth OS's `labyrinth-rollback last-update`
(Safe Mode's **Undo the last update**).

The recovery integration may say `rollback`, a program that takes `list`, a restore point's number and `undo`, and in words which
restore points the boot menu offers as older versions: `boot_menu` for a system that starts through systemd-boot, `boot_menu_grub`
for one on GRUB. Settings > Restore points then says how to use them. It may also name `start_once`, a program that starts a restore
point at the next start and only then (`list`, `set` with a number, `cancel`; the form of its answer is in
[INTEGRATIONS.md](INTEGRATIONS.md), "recovery"), and `taken`, the word on an older version's kernel line that says when it was
taken. An older Yggdrasil ignores all of these. Used by: Labyrinth OS's recovery file (labyrinth-recovery.conf).

### systemd-boot installs

What a system installed on systemd-boot looks like, for the programs that keep it starting afterwards
([INSTALLER.md](INSTALLER.md), "On systemd-boot"):

- `$BOOT` is `/boot`. The EFI partition is mounted at `/boot` when it holds the start-up images itself, or at `/efi` beside
  a boot partition (XBOOTLDR, FAT) at `/boot`.
- `/etc/kernel/cmdline` is written only by the installer: the OS's kernel options, `root=UUID=...`
  (`root=/dev/mapper/<id>-root` on an encrypted disk), `rootflags=subvol=@` on btrfs, `rw`. Anything else that adds words to
  the command line writes its own `/etc/cmdline.d/<owner>.conf` and rebuilds the images (`mkinitcpio -P`), which take
  `/etc/kernel/cmdline` and every `*.conf` under `/etc/cmdline.d` together; a drop-in can add words, never take one away.
  Yggdrasil's own is `/etc/cmdline.d/yggdrasil-bootscreen.conf` (comment lines and `splash`; for the animation and the
  picture `plymouth.ignore-serial-consoles` too, so that they show when the firmware has a serial console), written by
  Settings > Appearance > Boot screen for each choice and rewritten by a switch; GRUB's files are not opened on such a
  system.
- An encrypted / (LUKS2) is opened by the start-up image's `sd-encrypt` from `/etc/crypttab`'s line
  `<id>-root UUID=<LUKS UUID> none x-initrd.attach` (sd-encrypt copies the lines marked `x-initrd.attach` into every image;
  the installer writes the file anew: a comment line, that one, and those of the next point), with the password typed at its prompt. That password's
  key slot (Argon2id) is the only one of /, and there is no key file for it, in the images or in /. So every image must have the
  `systemd` and `sd-encrypt` hooks: the installer adds `sd-encrypt` with `/etc/mkinitcpio.conf.d/<id>-encrypt.conf` (before
  `resume` and `filesystems`), and stops before the first build when an image's settings, as mkinitcpio reads them for each
  preset, would lack either. The OS's own drop-ins keep both (a `HOOKS=` list of their own, read after the installer's,
  would drop `sd-encrypt`), and a preset that names a configuration file of its own, with which mkinitcpio reads no
  drop-in, lists both there.
- With /, every other partition that the installer formats is encrypted (LUKS2), but for the EFI partition and the boot partition. On systemd-boot and on GRUB
  each has a line in `/etc/crypttab`, `<name> UUID=<LUKS UUID> /etc/cryptsetup-keys.d/<name>.key`, without `x-initrd.attach` (swap's has the option `headless`, as there is no password to
  ask for); its key file on / (0400, the folder 0700); `/dev/mapper/<name>` in `/etc/fstab`; and the LUKS label `<OS>-<part>-crypt`. `<name>` is `<id>-home`, `<id>-var`,
  `<id>-srv`, `<id>-opt`, `<id>-swap`, and `<id>-swap2` and so on for further swap partitions. The disk's password opens each too, but for swap. A LUKS2
  token of the type `yggdrasil-keyfile` names the key file's slot and has the `salt` of the key in it, as `cryptsetup luksDump --dump-json-metadata` shows it:
  only a slot with that mark and that salt is the installer's to remove. An encrypted partition that an install keeps (its password is typed) gets the
  same line, key file and mark, and keeps its own password: the disk's does not open it. It keeps a LUKS label that is not an installer's, too (one that does not end in `-crypt`). In a system that is not encrypted its line has `none` for the key file, and each start asks for its password (or a key in the TPM that an earlier system set up opens it). Nothing
  can be resumed from such a swap partition: the OS's finishing program leaves it out when it chooses where to hibernate to, and writes `noresume` when there
  is nothing else (on GRUB the installer writes it). What repairs the system from outside opens these partitions with the keys on /.
- The main unified kernel images are `/boot/EFI/Linux/<id>-<pkgbase>.efi` (`<id>` is os-release's `ID`). The OS writes the
  presets, and each has its image made in one of two ways: by mkinitcpio, when the preset names it (`default_uki`), or by the
  OS's own hook after mkinitcpio's image (a program in `/etc/initcpio/post`), when the preset has only a `default_image`.
  The installer checks the presets before the first build, and that every image is there after it. Such a hook has to
  - wait for its turn when two builds run at once (the installer builds every kernel's images at the same time),
  - end with an error code when it made no image, so that `mkinitcpio -p` does too, and say why on standard error, which the
    installer shows.

  In the installer nothing else writes to `/boot` while the images are built.
- The kernel each image is built from is the file its preset reads (`default_kver`, else `ALL_kver`): a copy the OS keeps in
  `/boot`, or on `/`. The installer puts the package's own kernel there right before the images are built
  (`/boot/vmlinuz-<pkgbase>` for a preset that names no such file).
- Snapshot entries are `/boot/loader/entries/snapshot-*.conf`, each with a `sort-key` that starts with `<id>-snapshot-`
  (`<id>-snapshot-older`; earlier builds of Labyrinth OS wrote `<id>-snapshot-N`) and a `uki` line naming its file
  under `/boot/snapshots/` (Labyrinth OS's keeper). While the system is hibernated their names end with `.conf.hibernated`,
  which systemd-boot does not show. A rollback of version 1.1.0 or an earlier one kept the files it replaced in
  `/boot/rollback/<subvolume>/`. On an EFI partition kept as it is, the installer removes, after the Install click, an earlier
  install's `EFI/Linux/<id>-*.efi` and the snapshot entries whose `sort-key` starts with `<id>-snapshot-`, with the files
  under `snapshots/` their `uki` lines name, whether the entries are in the menu or out of it. Another system's snapshot
  entries and files stay, and so does a file that one of the remaining entries also names.
- `loader/loader.conf` is on the EFI partition, the only place systemd-boot reads it: `/boot/loader/loader.conf`, or
  `/efi/loader/loader.conf` beside a boot partition. The installer writes `timeout 2`, `editor no` and `default <id>-*.efi`;
  the OS's finishing program may narrow `default` to one image and set its own `timeout` (Labyrinth OS: `menu-hidden`, with
  systemd-boot's one-shot timeout showing the menu for 2 s after a start that did not reach the login screen).
- Once the install has made sbctl's keys (`/var/lib/sbctl/keys`, for an OS with `secure_boot = yes`), nothing the firmware
  starts may be unsigned, and nothing that lies on `/boot` or on the EFI partition is ever read to be signed: somebody who can
  write there could have put it there. The installer signs one file, `/usr/lib/systemd/boot/efi/systemd-bootx64.efi`, to
  `systemd-bootx64.efi.signed` beside it (`sbctl sign -s -o`: sbctl's list, `/var/lib/sbctl/files.json`, holds this pair and
  nothing outside `/`), and copies that onto the EFI partition: over `EFI/systemd/systemd-bootx64.efi`, and over the fallback
  copy `EFI/BOOT/BOOTX64.EFI` when it formatted the partition. bootctl install and update copy the `.efi.signed` file whenever
  it is there. The rest is the OS's to sign, from files on `/`, in its finishing program, which runs once the keys are there:
  the unified kernel images it builds, its snapshot entries' images, and memtest (`/boot/memtest86+/memtest86x64.efi`) when
  it is there. None of them belongs in sbctl's list. A `/boot/vmlinuz-*` is never signed. Every later build is signed the same
  way: on `/`, before it is put on `/boot` (`sbctl sign -o OUT IN`, without `-s`). Memtest's package puts its program only on
  `/boot`: the OS takes it from there once, when it is what the package's record says, keeps it on `/` and signs it there.
- sbctl's own hook for mkinitcpio (`/usr/lib/initcpio/post/sbctl`) does not keep to that: with keys there it signs the image where
  it lies on `/boot`, or the kernel there when the preset makes no unified image. An OS puts its own program in its place, at
  `/etc/initcpio/post/sbctl`; the installer cannot tell how a file was signed, only whether it is.
- An OS that takes snapshots of `/` keeps `/var/lib/sbctl` out of them (Labyrinth OS makes it a btrfs subvolume of its own
  before the installer makes the keys): whoever can read a snapshot could sign with them otherwise.
- After the finishing program the installer looks at everything a start may start: systemd-boot's program on the EFI
  partition, the fallback copy when it is a systemd-boot, the `.efi.signed` file, every `.efi` file under `/boot/EFI/Linux`
  and `/boot/snapshots`, and memtest when it is there. One that is not signed with the keys, and Secure Boot is not set up. No
  systemd-boot on the EFI partition, or no image in `/boot/EFI/Linux`, stops the install: that system would not start. Other
  files that the OS's own menu entries name are not looked at; the OS has to sign them itself. The installed system's first
  start looks once more before it enrolls the keys, and then at the files in sbctl's list too. A program of the OS that
  repairs the boot files (a rescue) keeps to the same rule: it signs on `/`, with the installed system's keys, and copies what
  it signed.
- A system starts through systemd-boot when `/etc/kernel/cmdline` exists; otherwise it is on GRUB.

Used by: Labyrinth OS (its clean-up and finishing programs, its snapshot keeper, rollback and rescue), Settings > Restore,
Settings > Appearance > Boot screen and the graphics card unlock (which is not armed on such a system).

### The new system's package lists

What pacman's `/var/lib/pacman/sync` holds in a system the installer made ([INSTALLER.md](INSTALLER.md), "The contract with
the OS's program"): no package lists (`*.db`, `*.db.sig`) unless the new system's own pacman fetched them, or the OS's image
carries lists of its own (mkarchiso's images carry none). The live system's lists, which the install copies in for its own
downloads (a chosen browser the medium lacks), go again at the end of step 8, before the OS's `finish` program runs, also
where a `pacman -Syu` that failed replaced some of them. They stay only when the install's `pacman -Syu` fallback worked: then
the new system has synced and its packages are up to date with its lists. Nothing else in the folder is touched. So an OS's
programs may read "no lists" as "this system never fetched its lists" and update the whole system first (`pacman -Syu`)
rather than install from lists as old as the medium. When the install cannot remove them, its log has a `WARN` line saying
so.

Used by: Labyrinth OS's labyrinth-apps (`never_synced`), through which go the optional parts labyrinth-first-components
installs at the first login and the component installs of Agora and the device offers.

### Package transactions (`/run/agora`, `yggdrasil-agora-packages@ID.service`)

What Agora's root helper (`/usr/lib/agora/pkg-root`, packages/agora-helpers) is asked to do for Agora, the device offers,
Settings or a component runs in a service of the system, `yggdrasil-agora-packages@ID.service`, so it goes on when the desktop
ends. The ID is digits and a `-`. `/run/agora` (0755) has the files of each. Everybody may read them, root alone writes them:

- `ID.json`, replaced in one step and never written in place: `uid` (who asked), `cancel` (the path of the cancel file), `words`
  (a list: `pacman` and its arguments, with `SNAP_PAC_SKIP=y` before it for an install without snapshots, or `component`,
  `setup` or `teardown`, and ids), `began` (milliseconds since 1970) and, once it is over, `code` and `ended`. `code` is the
  exit code: pacman's own, 130 after a cancel, 256 minus N when the signal N ended it.
- `ID.log`: what it prints, from the beginning, pacman's lines in English. `ID.err`: its standard error, when who asked has a
  place of its own for that.
- `ID.alive`: a named pipe that the service holds open for writing while it runs. A transaction runs as long as `ID.json` has no
  `code` and this pipe has a writer: opened with `O_NONBLOCK`, a read says `EAGAIN` then. At the end of the file, or without the
  pipe, the service is gone, and one without a `code` was killed. systemd is no witness: an update of systemd starts it anew in
  the middle.
- Other names there (`ID.asked`, `ID.new`) are not for readers.

The files of a transaction that is over go when a later one begins. The last one that is over stays until then, and so does one
that ended within the last minute. A restart empties the folder. In Rust this is `pkg_root::service` (`all`, `alive`, `follow`).

At a shutdown that nothing holds back, systemd waits up to 30 minutes for a pacman that has begun to change packages, before it
ends the network and the file systems. A request goes without a service, as every one did before, where systemd does not run the
computer or does not start the unit, when pacman may ask something, and for `pacman -D`.

With a service and without one, who starts the helper gets the same lines in the same order and the same exit code. A cancel ends
pacman with SIGINT (and SIGHUP a second later), at which it lets go of its lock. pacman's lines are English in every language.

Used by: Agora, which shows what runs or ended without it ([MARKETPLACE.md](MARKETPLACE.md), "When the desktop ends in the
middle").

### The operating system's catalog file (`catalog` in a `packages` integration file)

The JSON file Agora lists apps from: `apps` (each with `id`, `name`, `category`, `subcategory`, a `source` of type `pacman`,
`aur`, `flatpak` or `component`, and optional keys), `featured`, `tile_colors`, `local_builds`, `aur_updates_ok`
([MARKETPLACE.md](MARKETPLACE.md), "Writing a catalog file"). Unknown keys are ignored, so an older Agora accepts a newer
file. A source's package names, Flatpak app and component id are letters, digits and `-_.+@` and do not start with `-`;
an entry with any other name is not listed. Keys read only from this file, never from a repository a user added: `reviewed`, `publisher`, `editions`,
`preinstalled`, `repo`, `appstream`, `flathub`, `logo`, `icon_url`, `recommends`, `addon_of`, and `component` sources.

`addon_of` names the `id` of another entry of the same file: the entry is then that app's add-on, listed nowhere until the
parent's own package is installed, and then on the parent's page ([MARKETPLACE.md](MARKETPLACE.md), "Add-ons"). The parent
must be listed by the same edition and must not be an add-on itself, or the add-on is never listed. For a `component`
parent the own package is the `pkgbuild` of that component in the integration's `components` file. An Agora from before
this key ignores it and lists the add-on as an app of its own, with Get: a catalog with add-ons belongs with an Agora that
has the key.
Used by: Labyrinth OS (`/usr/share/labyrinth/agora/catalog.json`), LykanOS (`/usr/share/lykanos/agora/catalog.json`).

### The assistant's update verdict (`update_verdict` in an `assistant` integration file)

A file whose first line is `approved` or `held`, then one `name old -> new` line per update tried; Settings > General >
Software update reads it each time it shows the updates ([INTEGRATIONS.md](INTEGRATIONS.md), "assistant").
Used by: no assistant at present (Sarina's integration file, in Labyrinth OS's `sarina-git` package, names none); Settings
then says nothing about updates being tried.

### The appearance file (`~/.config/yggdrasil/appearance.conf`)

Dark or light (`style`), the colour scheme (`scheme`, [THEME.md](THEME.md#colour-schemes)) and the accent colour, written by
Settings > Appearance (`yggdrasil-conf`), re-read by programs at most once a second. `accent` is the accent in use: a scheme's own
one stands there too, so a program that knows no schemes is right about it. No such line: the operating system's default (its
branding, [INTEGRATIONS.md](INTEGRATIONS.md)), since nobody chose one.

`style_from = wallpaper` and `accent_from = wallpaper` (Match wallpaper in Settings, since 2026-12-25) say that the style, or the
accent, goes with the desktop's picture. `style` and `accent` are the values in force all the same, so a program that only wants to
look right needs neither line. Without them both were chosen by hand. The panel finds the values and writes them with
`ygg-theme apply --wallpaper`, which changes only what still goes with the wallpaper; `ygg-theme apply` with `--dark`, `--light` or
`--accent` takes that one's line away, and `--scheme` the accent's.

`drawing = software` (Settings > Displays > Drawing; `automatic` or no line otherwise) has the apps draw their windows on the processor.
`yggdrasil-ui` reads it when an app opens its window (`drawing::run`, which an app calls in place of `eframe::run_native`; it starts
the app once more when the driver opens no window, so an app that has read its input by then calls `drawing::run_once`, which does
not). An app with a repository of its own follows the line once it calls one of them.

These write the file: `ygg-theme` (`apply`, `cursor`, `cursor-size`; Settings and the panel run it), Settings itself (the icon pack,
the fonts, the two lines above and `drawing`), and the installer, which makes the first one. Each leaves the lines that it does not know as they are.
`ygg-theme` and the two lines take turns as described below. An `ygg-theme` of 1.1 or older leaves the two lines and
`drawing` out when it writes, so what it writes counts as chosen by hand, and both are chosen again after the update.

What was found in a picture is kept in `~/.cache/yggdrasil/wallpaper-colors`, a line for each file (its size, its time, `light` or
`dark`, its accent or `none`, its path). It can be deleted at any time.
Used by: the Argus app (`argus-tools/crates/argus-app/src/theme.rs`), every Yggdrasil app through `yggdrasil-ui`.

### The desktop's other settings files (`~/.config/yggdrasil/*.conf`, `/etc/yggdrasil/*`)

Read through the `yggdrasil-conf` crate: `idle.conf` (the idle manager), `lighting.conf` (the lights of keyboards and mice,
[packages/lights](../packages/lights/README.md)), `/etc/yggdrasil/greeter.conf` (the login screen's
design, session and wallpaper, [LOGIN_SCREEN.md](LOGIN_SCREEN.md)), and the power services' `/etc/yggdrasil/tuning.json`,
`case-fans.json`, `gpu-fan.json` ([packages/power-helpers](../packages/power-helpers/README.md)).
Used by: Labyrinth OS (its ISO profile ships defaults), LykanOS (`greeter.conf`, `idle.conf`).

**How these files are changed** (`panel.conf`, `display.conf` and `lock.conf` since 2026-12-25; `appearance.conf`, `wallpapers.conf`,
`zones.conf`, `notifications.conf`, `workspaces.conf`, `idle.conf`, `tools.conf` and the list `bar-hidden` since 2026-12-28;
`packages/yggdrasil-conf/src/conffile.rs`). They are `key = value` lines (`bar-hidden`: an id to a line) that several programs
write, of two versions while an update is under way. A save sets the keys that changed, each on the line it was on, and leaves every other line as it is, to the byte: keys and words that a newer version
brought, remarks, line ends. A key that is there twice counts by its last line (`lock.conf`: its first), and is there once after
it was changed. A key that is not there has its default; a file that Yggdrasil makes holds only what was chosen (the installer's
holds every key). The new file replaces the old one by a rename, with the old one's permissions, so a reader never finds half a
file; a link stays a link, and what it leads to is changed. What is no ordinary file (a pipe, a folder) is read as no file at
all, and a save is refused. Programs take turns with an exclusive `flock` on the folder
`~/.config/yggdrasil` itself. It is waited for half a second at most: then the save goes on without it, and looks once more
whether the file is still the one it read before it replaces it. Another program that changes these files does the same, or
replaces them by a rename.

**The pinned apps** (`~/.config/yggdrasil/dock`, else `/etc/yggdrasil/dock`, else `/usr/share/yggdrasil/dock`;
`packages/yggdrasil-conf/src/dock.rs`): one desktop id per line, with or without `.desktop`, `#` remarks. The panel and Agora
change the user's list in the same way as the files above, and leave its remarks where they are. A list that names no app counts
as missing, so the next one is shown: that goes for an empty file too, which older versions left when the last app was taken off.
Since 2026-12-25 a list that is empty on purpose says so with the line `# empty on purpose: no app is pinned`; an older
Yggdrasil shows the default list for it. The id `finder` alone means `minos`.
Used by: Labyrinth OS (`/etc/yggdrasil/dock`, and the live session's own list).

### A wallpaper's text file (`NAME.txt` beside `NAME.png`)

What a picture says of itself, for any picture that is offered as a wallpaper: a file in the same folder with the same name and
the ending `.txt` (`himeji.txt` for `himeji.png`, `himeji.jpg` or `himeji.webp`). Every line of it can be left out, and so can the
file: then the picture is a photo that is named after its file. The wallpaper itself stays a plain picture, named in
`~/.config/yggdrasil/wallpaper`, so a program that knows only pictures needs none of this.

    # a remark
    title = Himeji
    place = Himeji, Hyogo Prefecture
    figure = Osakabe, the lady of the castle
    about = The great white keep of Himeji Castle above its moat, with the cherry trees in bloom.
    maker = Artifex Technologies
    license = MPL-2.0
    source = https://en.wikipedia.org/wiki/Himeji_Castle
    enlarge = whole
    middle = 558
    middle_down = 143
    tint = #101b42
    accent = #ffc6d6
    strong = #f78fb0
    day = himeji.day

| Line | What it says |
| --- | --- |
| `title` | the picture's name, shown and read out in place of the file's name (up to 60 characters) |
| `place` | the town and the region of the real place |
| `figure` | whose tale the picture tells |
| `about` | one or two plain sentences for a person who asks what they see (up to 600 characters) |
| `maker`, `license` | who made it, and under which terms it may be used |
| `source` | the address of a source of these facts; as many lines as there are sources |
| `enlarge` | `whole`: a picture of painter's points, which are enlarged as points and never blurred ([PANEL.md](PANEL.md), "The wallpaper") |
| `middle` | the column, counted from 0 in the picture's own points, that stays in the middle of a screen that is narrower than the picture |
| `middle_down` | the row that stays in the middle of a screen that is wider than the picture |
| `tint`, `accent`, `strong` | colors that go with the picture, `#rrggbb`: a ground, one that stands out on it, and a stronger one |
| `day` | the picture's day file ([packages/daylight](../packages/daylight/README.md)): with it the picture goes through the day. A plain file name in the same folder: with a path, a link, or a day of another size than the picture (a PNG), the picture stays as it is |

It is UTF-8 text, one `key = value` to a line. A line that starts with `#` is a remark, a line with a key that is not in the table
is left out, of two lines with the same key the last one counts (but every `source`), and control characters are taken out. A
file of more than 16 KB, one that is not text and anything that is no plain file (a pipe, a folder) counts as no file. A new line
may be added to the table later, so a reader leaves out what it does not know. In Rust this is `yggdrasil_conf::wallfacts`, which
also works out where the picture lies on a screen (`Facts::place`).

Written by: whoever makes the picture; Yggdrasil's own come with the package yggdrasil-wallpapers.
Used by: the panel (the wallpaper and the notch), the lock screen, the login screen and Settings. The panel, the lock screen and
Settings use `day`.

### The wallpapers on offer (`~/.config/yggdrasil/wallpapers.conf`)

The folders, the slideshow and the light of each picture, one `key = value` to a line (`yggdrasil_conf::wallpapers`):

| Line | What it says |
| --- | --- |
| `folder` | a folder of pictures besides the built-in ones, as many lines as there are folders |
| `slideshow` | `on`: the picture changes by itself |
| `every` | the minutes between two pictures: 5, 15, 30, 60 or 1440 |
| `skip`, `skip_built_in` | a folder that the slideshow leaves out, and `yes` when it leaves out the built-in pictures |
| `light` | `sunrise`, `day`, `sunset` or `night`, a space, and the whole path of a picture that has a day: it stays in that light. Without a line it follows the day. Of two lines for one picture the last one counts |

A line with a key that a program does not know stays in the file when it is written,
as does a remark or a line that is not understood. The line of a picture that is gone stays: when the picture is back,
it has its light again. Only another choice of its light changes the line.
Written by: Settings and the panel (the notch).
Used by: the panel, the lock screen (`light`) and Settings.

### The default system font (`/usr/share/fontconfig/conf.avail/58-yggdrasil-default-font.conf`)

yggdrasil-theme's fontconfig file, linked into `/etc/fonts/conf.d` by fontconfig's own pacman hook: Atkinson Hyperlegible for
`sans-serif`, `sans` and `system-ui`, Atkinson Hyperlegible Mono for `monospace`, the first choices of `yggdrasil-conf`'s
`fonts.rs`. A chosen font (`56-yggdrasil-font.conf`, the user's or the computer's, [APPS_SETTINGS.md](APPS_SETTINGS.md))
is read before it and wins; it wins over the distribution's `60-latin.conf`. GTK and GNOME's settings store keep font names
of their own: yggdrasil-theme's `/usr/share/glib-2.0/schemas/90_yggdrasil.gschema.override` names the same two defaults for
`font-name`, `document-font-name` and `monospace-font-name` (`org.gnome.desktop.interface`), and `ygg-theme fonts` writes a
chosen font there and as `gtk-font-name` in GTK 3 and 4's settings.ini (Settings > Appearance > Fonts runs it).
Used by: every program that asks fontconfig for a generic family on a system with yggdrasil-theme (Labyrinth OS, LykanOS);
the GNOME names by GTK 4, libadwaita and Electron programs and the desktop portal's GTK backend.

### The cloud drives list (`~/.config/yggdrasil/cloud-drives.conf`) and their mount units

Settings > Cloud storage writes it and Minos reads it (it watches the folder, so its Cloud storage section follows
without a restart); both through `packages/clouddrives`. `[remote NAME]` sections (`type` = rclone's type, `mount` = the
folder) are rclone remotes; `[folder NAME]` sections (`path`) are folders a sync app keeps. A remote is mounted by the
user unit `~/.config/systemd/user/yggdrasil-cloud-NAME.service` (written when Mount or "Mount at sign-in" is first
used), except Proton Drive's remote `proton`, which uses `proton-drive.service` shipped with Minos. Format and rules:
[packages/clouddrives/README.md](../packages/clouddrives/README.md). The folder belongs to the unit. Whether a drive is
on is read from the mount table (`fuse.rclone`, source `NAME:`, or `REMOTE:FOLDER` for an alias), never from files in the
folder: what a program saves there while it is off goes into the cloud at the next start. How:
[keys/minos.md](keys/minos.md).

- **The steps around the mount** come from Minos, as a drop-in for all these units:
  `/usr/lib/systemd/user/yggdrasil-cloud-.service.d/50-minos.conf`. It runs `minos-cloud park-uploads UNIT` before the
  mount, `resume-uploads UNIT` after it and `put-back UNIT` at the end (`UNIT` without `.service`; without a unit they
  are for Proton Drive, whose own unit has the same steps). `park-uploads` fails when the drive has to stay off. The
  drop-in sets no start time, and `park-uploads` keeps within systemd's minute and a half. For a unit that the list does
  not have, or that somebody changed by hand, the steps do nothing. A unit starts without Minos too.
- **In `$XDG_RUNTIME_DIR`**, for one session: `yggdrasil-cloud-NAME.sock` is the control connection of the mount's
  rclone (its remote control, without a password, that only this account can open); by it Minos sends what waits.
  `yggdrasil-cloud-NAME.ahead.sock` is that of the rclone that asks the cloud before the mount, and is gone when the
  mount starts. `yggdrasil-cloud-NAME.env` has rclone's flags for the mount as variables, among them the control
  connection, and for an alias its own cache (`RCLONE_CACHE_DIR`); it is gone when the unit has ended.
  `yggdrasil-cloud-NAME.stay` lists the uploads that stay with rclone, for the step after the mount.
  `yggdrasil-cloud-NAME.wanted` is a datagram socket on which `resume-uploads` hears which files to send now, each
  datagram one path in the drive; it is there while that program has something to send.
  `yggdrasil-cloud-NAME.why` says in one sentence why the drive stays off when its files are the reason.
  Proton Drive's are `rclone-proton.sock`, `rclone-proton-ahead.sock`, `proton-drive.env`, `proton-drive.stay`,
  `proton-drive.wanted` and `proton-drive.why`. `minos-cloud.lock` is locked while an alias takes its uploads out of
  the cache that all drives share, and while Minos moves a waiting file out of the cache of a drive that is off; every
  `park-uploads` waits for it once, before its rclone starts.
- **rclone's cache** is `~/.cache/rclone` (`vfs/NAME` and `vfsMeta/NAME`) for all drives but those that are an alias:
  each of these has `~/.cache/rclone/minos-cloud-caches/NAME`, with the same two folders in it.
- **Files wait** in `~/.local/share/minos/cloud-waiting/NAME` and `~/.local/share/minos/proton-waiting` until the cloud
  has them; what comes from another disk waits on that one, in `.waiting for NAME` (`.ProtonDrive waiting`) beside the
  drive's folder or in `~/.cache/rclone/minos-cloud-waiting/NAME` (`~/.cache/minos-proton-waiting`). They may be the
  only copy, so nothing but Minos deletes there. What is known of a drive from one start to the next is in
  `~/.local/state/yggdrasil/minos-drive-NAME.json`.
- **`minos-cloud not-in NAME TYPE FOLDER`** prints how many files are not in the cloud, and the folders they would go
  to: `{"files": 3, "to": ["/home/me/Cloud/NAME (not uploaded)"]}`. **`minos-cloud move-out NAME TYPE FOLDER`** moves
  them there and forgets the drive; it fails while the drive is mounted. Settings calls both when it removes a drive,
  and when it adds one under the name of an earlier one. An older Minos does not know them and fails; the files stay
  where they are then.
- **`packages/clouddrives`**: `add` and `remove` return what was moved out (`Left`: how many files, and the folders).
  `add` takes the system it runs programs on, and refuses a folder with something in it and the folder of another drive
  (`check_folder`, `clash`). `unmount` and `remove` also clear a unit that ended as failed. `not_in` asks Minos as
  above, `why` reads the sentence above, `own_unit` says whether the unit is as Settings writes it, `valid_new_name`
  which name a new drive may have, and `files_wait` whether something is in the two waiting places of the data folder.

Used by: Minos, Settings.

### File tags (`user.xdg.tags`, `~/.local/share/yggdrasil/tags`)

A file's tags are its `user.xdg.tags` extended attribute, names separated by commas (`Red,Work`), the freedesktop convention
other file managers read and write too. On a disk without extended attributes they are kept in `fallback.json` by the file's
full path; the known tags and their colours are in `tags.json`; every change takes the `.lock` there first (flock). Both go
through `packages/tags`; format and rules: [packages/tags/README.md](../packages/tags/README.md).
Used by: Minos, Saga (Notes; its own repository, by git URL pinned to a commit).

### The `yggdrasil-ui` crate (a git dependency)

The egui apps' shared look: palette and accent, widgets, small windows (`smallwin`), tabs and rows that go sideways (`sideways`), the system font, accessibility (`theme::apply_accessibility`),
drop-downs (`packages/yggdrasil-ui`). Programs outside this repository depend on it by git URL pinned to a commit, so a change
to its public functions reaches them only when they move their pin. Its functions take eframe's and egui's types, those of
eframe/egui 0.38, so a program moving its pin to a commit with 0.38 moves to eframe 0.38 with it
(and leaves eframe's `system_fonts` off as this repository's apps do, or gets the font scan they avoid:
`packages/yggdrasil-ui/Cargo.toml`). `fonts::install` and every reload of the fonts set the context's font providers to
yggdrasil-ui's own (Chinese, Japanese, Korean and Arabic from the installed Noto fonts, looked up only when such a letter is
drawn), in place of eframe's.

It also builds for Windows (`.github/workflows/windows.yml`), with the look, the title bar, the controls and tables. There it reads no
settings, writes none and starts no program: a window has the built-in settings and egui's own fonts. The modules `contained`, `dnd`,
`privacy_prefs`, `single`, `sysicon`, `touchmove` and `winsize` are not there. For the same reason no file in this repository has a name
that Windows does not allow (`tests/file_names.sh`): Cargo fetches all of it.
Used by: Icarus (`crates/icarus-app`), Saga (Notes, its own repository), and every egui app here.

### The compositor's headless mode and control socket (`yggdrasil-compositor --headless`)

Virtual outputs, a virtual keyboard and mouse, window lists and screenshots driven over a control socket, for tests only
(never the real devices): [packages/compositor/README.md](../packages/compositor/README.md), "The headless test mode".
Used by: the Argus app's `argus-tools/crates/argus-app/smoke-yggdrasil.sh` (the app against its fake Flipper, in CI).

### Turning one screen off and on again (`power NAME again` on the compositor's control socket)

A line of `outputs` ends in the word `again` when the compositor would turn that screen off and on now. `power NAME again` does
it, and is refused with the reason in words for any other screen (virtual, off, a copy or copied, recorded or streamed, just
done), and while the session is locked. `outputs` may get more words at the end of a line later: readers look for the words they
know. Used by: `yggdrasil-screenwatch` (the button in its notice); Labyrinth's self-check reads `outputs`.

### The compositor's frame-times stream (`frame-times NAME` on its control socket)

One line for each page flip of a screen, for measuring how frames reach it (a game's frames against the screen's flips). On
every backend but the nested window, `frame-times NAME` on the control socket (`$XDG_RUNTIME_DIR/yggdrasil-compositor-*.ctl`,
or `yggdrasil-compositor ctl frame-times NAME`) keeps the connection open and writes a header, then a line per flip:

```
frame-times NAME refresh_mhz=N
flip seq=N t_us=N since_us=N game=0|1 game_since_us=N commit_us=N direct=0|1 vrr=0|1
```

- `seq`: the kernel's frame number of the flip (0 on a driver that gives none; the headless backend counts its own flips).
- `t_us`: when it flipped, CLOCK_MONOTONIC in microseconds; `since_us`: since the screen's flip before (absent on the first).
- `game`: the flip shows a new frame of the full screen window. `game_since_us`, since the last flip that showed one, and
  `commit_us`, from that window's last commit before the frame was queued to the flip, come only with `game=1`, each only
  when known.
- `direct`: the frame went to the screen directly (scanout); `vrr`: variable refresh was on. A frame sent again while a game stands still under
  variable refresh is a flip like any other, with `game=0 direct=0 vrr=1`.
- An unknown screen answers `error: no output NAME`. A reader that stops reading is let go once its socket is full; the
  compositor never waits for it. Nothing is measured for a screen no one watches.

Provided by `packages/compositor/src/frametimes.rs`. Used by: measurements by hand
(`yggdrasil-compositor ctl frame-times NAME > frametimes.txt`).

### Sandboxes' own Wayland sockets (wp-security-context-v1)

The compositor offers `wp_security_context_manager_v1` (version 1) to ordinary clients. A sandbox makes a listening socket and
hands it over with `create_listener`, sets its engine, app id and instance id, then calls `commit`. Clients that connect
through that socket are offered no privileged global (the list is in [packages/compositor/README.md](../packages/compositor/README.md),
"Sandboxed programs"). The compositor stops listening when the sandbox closes the other end of the close fd.
Used by: Flatpak; Limbo's Wine sandbox.

**A guest's windows.** With the engine `io.github.artifex_technologies.limbo` and the app id `guest/NAME/COLOUR`, everything that comes
through the socket belongs to that guest: its windows get a frame in that colour, a tag with the name, and titles that begin with
`NAME: `. NAME has 1 to 64 letters, digits, `.`, `_` or `-`; COLOUR is `blue`, `teal`, `green`, `yellow`, `orange`, `red`, `pink` or
`purple`. A colour this compositor does not know is shown as grey, and a name written in another way as "a Limbo guest": what says
it is a guest never goes without a frame. Any other app id of Limbo's (a Wine profile's name) is an ordinary sandbox.
**In the lists of windows** (`zwlr_foreign_toplevel_manager_v1`, `ext_foreign_toplevel_list_v1`, the control socket) each of its windows
has the app id `guest/NAME/COLOUR`, with or without `/throwaway` on the socket, and never the one its program chose (YGG-747). The
unknown colour is `grey` there, the badly written name `a Limbo guest`. No other window has an app id that begins with `guest/`: a program
that asks for one gets it with `-` for each `/`. The dock, the taskbar, the switcher and the Task Manager show by it which guest
it is; `yggdrasil_conf::guest` reads it.
**A throwaway guest** has `guest/NAME/COLOUR/throwaway` (YGG-770). Nothing passes between its programs and any other: no clipboard, no
primary selection and no drag, in either direction, nor between two programs of that guest. Such a program sees the global
`yggdrasil_closed_selection_v1` (version 1, no requests), and no other program does: Limbo looks for it on the guest's socket before it
shows anything, since an older compositor draws the frame and shares the clipboard.
Provided by `packages/compositor/src/guests.rs`, `src/closed.rs`. Used by: Limbo (`limbo launch`, `limbo instance open`; its viewer for
untrusted files, LIM-73).

### Notifications that ask (`org.freedesktop.Notifications`)

A notification with two buttons or more and `expire_timeout` 0 (`notify-send -t 0 -A KEY=LABEL -A KEY=LABEL`) is a question: it
stays on screen, and in the list with its buttons, until it is answered, closed by its program, or that program's connection ends.
With one button, or another expiry, it goes after its time as any other. While it waits it belongs to the connection that asked:
`ActionInvoked` and `NotificationClosed` go to that one alone, a `Notify` with its number from another connection gets a new number,
and a `CloseNotification` from another does nothing. A question that finds 200 waiting is closed at once with reason 4. Anything else
is replaced and closed by its number from any connection, and its signals go to everyone. The whole rule:
[NOTIFICATIONS.md](NOTIFICATIONS.md), "A question that waits for an answer". Of any notification's title and text 1,000 characters
each are kept and can be read in the list; what goes beyond is cut off.
Used by: Labyrinth OS (the firewall's "Let this program out?" and the malware scan's "Malware quarantined", both by `notify-send`).

### The screen reader switch (`/usr/bin/yggdrasil-screen-reader`) and the session's autostart target

The program Super+Alt+S runs (package `yggdrasil-session-base`, `packages/session/src/screen_reader.rs`): started with no
arguments it starts Orca in a session of its own when no process named `orca` runs, and stops Orca when one does; its exit
code is its notification's. `yggdrasil-session.target` (the session's start) binds `graphical-session.target` and wants
`xdg-desktop-autostart.target`, so a user unit linked into that target's wants starts with every session.
Yggdrasil's own entries in `/etc/xdg/autostart` (the panel, idle, the password box and the rest) say `OnlyShowIn=Yggdrasil`: in
another desktop's session on the same computer none of them starts (`tests/pkgbuilds/autostart_entries.sh` holds it there).
Used by: Labyrinth OS's live medium (`labyrinth-live-screen-reader.service`: after its boot entry with speech the live
session runs the switch by itself, so Orca reads the installer).

### The login screen's start (`/usr/lib/yggdrasil/greeter-cage`)

What an operating system's greetd config runs for the login screen (package `yggdrasil-lock`,
`packages/lock/src/greeter_cage.rs`): it takes no arguments, reads the system's keyboard layout
(`/etc/X11/xorg.conf.d/00-keyboard.conf`, else `/etc/vconsole.conf`, else US) into `XKB_DEFAULT_LAYOUT`, `XKB_DEFAULT_VARIANT`
and `XKB_DEFAULT_OPTIONS`, puts Yggdrasil's pointer first in `XCURSOR_PATH`, and becomes `cage -s -- /usr/bin/yggdrasil-greeter` (cage from PATH), so its exit status is
cage's (127 when there is no cage). The login screen gets the same PATH and finds `busctl` and `fc-match` there. Any wrapper
around it (clearing the console) stays the operating system's ([LOGIN_SCREEN.md](LOGIN_SCREEN.md), "Keyboard layout").
Used by: Labyrinth OS and LykanOS (`/etc/greetd/config.toml`, and the live medium's `live.toml`).

## Used by Yggdrasil (provided elsewhere)

| Contract | Provider | Used here by |
| --- | --- | --- |
| `heimdall-fileguard scan --json` and `extract --json` | Heimdall | Settings > Appearance > Fonts (every added font file); Minos unpacks ZIP, tar and single-file compressions, whatever their name, with `extract`, one file of them with `extract --file NAME` (HEI-118, 2026-12-22; an older Heimdall answers that with exit 2 and no document, and Minos then has the whole archive unpacked and keeps the file), and reads `refused`, `kind`, `limit`, `value`, `max`, `allowable`, `scan`, each file's `path` and `clamav`, and `skipped`: what was left out is listed with its `reason` (`packages/minos/src/archive.rs`, `guard_extract`) |
| `~/.config/heimdall/privacy.json` (`downloads_guard`, `remove_hidden_info`, `lookalike_warnings`, ...) | Heimdall | Settings > Security > Privacy writes it (`yggdrasil_ui::privacy_prefs`); Minos, Settings and Agora read it |
| the security monitor's loopback API (the `security` integration's `api`): `GET /v1/alerts?n=500` and, to wait for the next alert, `GET /v1/alerts/wait?after=N&timeout=S` (`{"seq":M}`; a 404 means it cannot be waited on); an alert's `time` and `fields.since` (what a critical one is known by; `since` is the same over Heimdall's restarts, and missing for an event of its own moment and from a Heimdall before 2026-12-23); `fields.sha256` with `GET /v1/quarantine` (`sha256`, `status` "released": the file was judged good, "immune" with `confirmed`: malware since then) | Heimdall | the panel's security notifications (`packages/panel/src/notify.rs`, `AlertWatch`, `Feed`) |
| `heimdall-multilink status --json` | Heimdall | Settings > Wi-Fi & network > Several connections at once |
| `heimdall-net-gate get`, `pkexec /usr/bin/heimdall-net-gate set yes\|no` | Heimdall | Settings > Wi-Fi & network > Connect before sign-in; Safe Mode without network asks `get` and waits for the gate to let go before it switches networking off |
| Remote-access holds: the switch `/etc/heimdall/remote-access-holds.json` (`{"auto_hold": true}`), the records `/var/lib/heimdall-holds/holds.json`, `heimdall-respond.path`; changed with `pkexec /usr/bin/heimdalld respond on\|off` (exit 0 done, 1 not changed; on starts the unit too) and `pkexec /usr/bin/heimdalld respond release ID\|all` (exit 0 released, 1 not fully, 2 no such hold), under Heimdall's polkit action `org.heimdall.respond`. The oldest Heimdall supported is the one of 2026-12-02, the first with `respond on\|off`: without `/usr/share/polkit-1/actions/org.heimdall.respond.policy` Settings says that an update is needed and offers nothing | Heimdall | Settings > Security > Remote access (`packages/settings/src/holds_ui.rs`) |
| Names beside addresses: the switch is Heimdall's NetworkManager drop-in `/etc/systemd/system/NetworkManager.service.d/heimdall-dns-names.conf` (there is on); changed with `pkexec /usr/bin/heimdalld dns-names on\|off` (exit 0 done; 1 not done, or on with a restart that failed, its first error line saying which), under Heimdall's polkit action `org.heimdall.dns-names`, whose file `/usr/share/polkit-1/actions/org.heimdall.dns-names.policy` is there exactly when Heimdall has the switch | Heimdall | Settings > Security > the monitor's page, Names beside addresses (`packages/settings/src/dnsnames_ui.rs`) |
| `pkexec --disable-internal-agent /usr/bin/labyrinth-hibernated DEVICE` (its polkit action `org.labyrinth.hibernated` lets the person at the computer do it without a password): whether a hibernated system has a disk open. With exit code 0 the first line is `none`, `other`, `image` or `unknown`, and the second the reason for the last two; it takes nine seconds at most | Labyrinth OS (`labyrinth-tools`; its docs/CONTRACTS.md) | Minos, before it mounts a disk (`packages/minos/src/hibernated.rs`; [keys/minos.md](keys/minos.md)). `none` and `other`: it is mounted. `image`: it is not. `unknown`, any other exit code or word, and no answer within 15 seconds: the person is asked, and a drive that was just plugged in stays closed. Where the program is not there nothing is asked |
| The reading font packages `ttf-atkinson-hyperlegible-next`, `ttf-atkinson-hyperlegible-mono`, `ttf-lexend`, `otf-opendyslexic`, `otf-opendyslexic-mono` (and Arch's `ttf-atkinson-hyperlegible`) | Labyrinth OS's `[labyrinth]` repository (its docs/CONTRACTS.md) | yggdrasil-theme's depends (the two defaults), yggdrasil-settings' (all six) |
| Every session's RLIMIT_NICE 20, soft and hard (back down to nice 0, never below), from `/etc/security/limits.d/20-labyrinth-nice.conf` through pam_limits, for the desktop's session and `user@.service` | Labyrinth OS (`labyrinth-system-files`; its docs/CONTRACTS.md) | the Task Manager's Efficiency mode turning off completely (`packages/taskmanager/src/efficiency.rs`); where the limit is lower it says the priority stays low until the program restarts |
| A hold while programs are updated: a logind inhibitor of root's (uid 0) with who `Software update`, mode `block`, whose what holds `shutdown` and `sleep`, from before the first package changes until the package manager's process has ended (for another program that uses pacman's library, until it has let go of pacman's lock). logind alone says whether it is there; how far the update is comes from the file of the bar item that counts `packages` (docs/INTEGRATIONS.md, `bar-item`). logind itself holds back no sign-out, so Yggdrasil does, whoever signs out and whoever runs the update. The system cancels a restart that was planned before (`shutdown -r 23:00`) when the hold begins, so nothing here plans one. Any other program's `block` hold is found the same way and named by its own who and why. On a system that takes no such hold, nothing waits | Labyrinth OS (its docs/CONTRACTS.md, "The hold while packages change"); any other program for its own | `packages/yggdrasil-conf/src/hold.rs`: `yggdrasil-logout` before it closes the first window, also for the computer's own power button, which logind then refuses; the session's end and Safe Mode's restart, the login screen's Restart and Shut down, and its Suspend when logind refused it (`packages/lock/src/power.rs`), Sleep and Hibernate in the panel, yggdrasil-idle's sleep and lid, the battery watch, the installer's Restart now (`packages/installer/src/restart.rs`) |
| What an update left to repair: `/run/labyrinth-update-problem.json`, root's (another account's file there is not read), there while an update has left something to repair, above all while this computer may not start again, and written or removed before the hold above goes; so Yggdrasil looks for it once nothing holds. A JSON object with the texts `title` and `text`, shown as they are (control characters apart, 80 and 1000 characters at most), and `command`, what repairs it in a terminal (200 at most; Yggdrasil shows it and never runs it). That the file is there counts: one that cannot be read, or is over 1 MiB, gets words of Yggdrasil's own. One exception: a note that can be read and has `may_restart` with the value `true` holds nothing back, since this computer starts by itself all the same; without the key, or with anything else in it, it holds as before. While an update holds, that comes first, since it may be the repair. The restart, the shutdown, the log-out and Hibernate ask then; what sleeps by itself only suspends, except on an almost empty battery. On a system without this file nothing asks | Labyrinth OS (its docs/CONTRACTS.md, "How it ended") | `packages/yggdrasil-conf/src/hold.rs` (`note`): `yggdrasil-logout`, the session's end and Safe Mode's restart, the login screen's Restart and Shut down (`packages/lock/src/power.rs`), Hibernate in the panel, yggdrasil-idle's hibernation and lid. Also the note with `may_restart` (`left`): the panel's notifications after an update (`packages/panel/src/updated.rs`) and Agora's Updates page (`packages/market/src/after.rs`), which show its own words, as an ordinary notification and on an amber card |
| The running kernel was replaced: `/run/labyrinth-kernel-replaced` is there while the running kernel is not installed any more and another one is there to start. That it exists is what counts; its line, the version of the kernel that runs, tells whether that was said before (each later change of a kernel writes the file anew). It says nothing about how the update ended: beside a note in `/run/labyrinth-update-problem.json` without `may_restart` nobody proposes the restart, and an update may still be running (the hold above). For the NVIDIA driver nothing is agreed: Yggdrasil compares `/sys/module/nvidia/version` with the version in the name that `/usr/lib/libnvidia-ml.so.1` leads to | Labyrinth OS (its docs/CONTRACTS.md, "A restart wanted because the kernel was replaced") | `packages/yggdrasil-conf/src/restart.rs`: the panel's question "Restart to finish the update" (`packages/panel/src/updated.rs`), Agora's Updates page (`packages/market/src/after.rs`) |
| What lies beside a note: `Name.assets` (its pictures) and `Name.mtzy` or `Name.EXT.mtzy` (its drawing), by file name alone | Saga (its docs/MTZY.md) | Minos takes them along when it moves or copies the note, and a folder `Other.assets` that the links in its text lead to (`](Other.assets/...)`, from before it was renamed). When the note gets another name (renamed, a copy beside it, "Keep both") its drawing is called `NEW.EXT.mtzy`: that one is the note's whatever its manifest says (`packages/minos/src/notes.rs`) |
| Which files open in a throwaway guest: `/var/lib/limbo/viewer.json` (`{"format": 1, "types": [MIME type, ...], ...}`, compared without regard to capitals; missing, unreadable or of another format: none), and `limbo view [--internet] -- FILE`, one file a call, as the person and in their session, which says everything itself as notifications. Its key `copies`, a list like `types` (missing: none), names what `limbo harmless -- FILE` makes a harmless copy of, called the same way; the copy lies beside the file. Its key `texts`, another such list, names what `limbo harmless --text -- FILE` makes a copy of whose text can be searched | Limbo (its docs/CONTRACTS.md, "Which files can be opened in a throwaway guest") | Minos's right-click menu, "Open in a throwaway guest", the same "with internet", "Make a harmless copy" and the same "with text" (`packages/minos/src/throwaway.rs`). A file's type is the one that its name's ending has in shared-mime-info's `globs2`, not its content's |
| `sarina fleet-status --json` | Sarina | the Agents bar add-on (`packages/agent-usage`) |
| Sarina's app host on `$XDG_RUNTIME_DIR/labyrinth-sarina/app.sock` (protocol 1.0; this account's peer only, checked with SO_PEERCRED): one JSON object per line, a `hello` each way (the host's names itself `sarina` and lists the `ops` it answers; the window shows only those), then requests by `id` (`state`, `sessions`, `session`, `start`, `cancel`, `approve`, `events`, `memory`, `memory_review`, `tiers`, and `notes`, `note` and `note_save` for the notes, asked for only on the page Memory; at most 1 MiB a line, answers at most 16 MiB; `too_large` keeps the request's `id`, `"id": null` only for a line the host could not use; a second answer to a card is `conflict`) and events after a `seq` (`resync` when some left the host's ring, `sessions_changed` with `run_id` "" when a conversation was saved; event lines have no bound, so the window caps every line at 16 MiB and skips an event past it: a notice, the link made again, `events` after that event, the state and conversation read again) (Sarina's docs/CONTRACTS.md, "The app host") | Sarina | Sarina's window (`packages/sarina`; every field it reads is in `src/proto.rs`) |
| `fwupdmgr get-updates --json`, `get-remotes --json`, `refresh` and `update --no-reboot-check --no-metadata-check DEVICE-ID` (fwupd 2.x; its polkit actions decide what needs a password) | fwupd (Arch's package), brought by the OS's component `firmware-updates` (Labyrinth's components.json and Agora entry of that id) | Settings > General > Software update > Firmware (`packages/settings/src/firmware.rs`) |

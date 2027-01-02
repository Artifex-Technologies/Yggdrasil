# The installer

`yggdrasil-installer` installs an operating system from its live medium. Yggdrasil supplies the window (the same egui look as
Settings and Minos, no other toolkit) and, in the same package, `yggdrasil-install-system`, a program that does the work from an
archiso medium; an operating system uses it, or names a program of its own that keeps the contract below. The two meet in an
integration file (see INTEGRATIONS.md):

```
# /usr/share/yggdrasil/integrations/<os>-installer.conf
kind = installer
command = /usr/bin/yggdrasil-install-system
```

Without such a file the window says the system has no installer and offers nothing.

## Walkthrough

The pages in the order they come, each as the window shows it (`yggdrasil-installer --demo PAGE`: a sample computer with a
disk that holds Windows, a sample account, made-up networks; nothing is installed). What each page does in detail is under
"The pages" below.

The window opens at 1100 by 620 points, so it fits a 1366 by 768 screen. A page or list with more than fits scrolls, and its
scroll bar shows all the time, beside the content, not only under the pointer; Back and Next stay in place
(`a_page_with_more_below_shows_its_scroll_bar`).

1. **Welcome**: the language the installer and the new system speak.

   ![The installer's Welcome page](../assets/screenshots/installer-welcome.png)

2. **Appearance**: the desktop's layout (top bar and dock, or a taskbar) and the system font.

   ![The installer's Appearance page](../assets/screenshots/installer-appearance.png)

3. **Network**: join a wired or Wi-Fi network first, or go on without one; a hidden network by its name, with this computer's
   own address for a network that reserves one.

   ![The installer's Network page (made-up networks)](../assets/screenshots/installer-network.png)

   ![The installer's Network page, joining a hidden network](../assets/screenshots/installer-network-hidden.png)

4. **Keyboard**: first the arrangement (QWERTY, QWERTZ, AZERTY, Dvorak, Colemak, other alphabets), then the layout by name,
   tried in the box on the page.

   ![The installer's Keyboard page](../assets/screenshots/installer-keyboard.png)

5. **Time zone**: click your part of the world map, or pick from the short list beside it (the second picture in the light
   style).

   ![The installer's Time zone page](../assets/screenshots/installer-timezone.png)

   ![The installer's Time zone page in the light style](../assets/screenshots/installer-timezone-light.png)

6. **Disk**: the disk, then how: beside Windows, erase all of it, or partitions by hand; encryption is on by default. Next
   asks once more before anything is written, and from then on the system is copied while the remaining pages are answered.

   ![The Disk page: the sample disk, before the way is chosen](../assets/screenshots/installer-disk.png)

   ![The Disk page: beside Windows](../assets/screenshots/installer-disk-beside.png)

   ![The Disk page: partitions by hand (sample disks)](../assets/screenshots/installer-disk-manual.png)

   ![The question before two disks are changed: the system on one, /home on the other](../assets/screenshots/installer-disk-two-ask.png)

   ![The Disk page's question before the disk work starts](../assets/screenshots/installer-disk-erase.png)

7. **Your account**: your name, the account name made from it, the computer's name and the password (a sample name here).

   ![The installer's account page](../assets/screenshots/installer-account.png)

8. **Browsers** (only when the system offers a list): one or more, and which is the default.

   ![The installer's Browsers page](../assets/screenshots/installer-browsers.png)

9. **Optional parts** (only when the system offers some, such as Labyrinth's AI and security).

   ![The installer's optional parts page](../assets/screenshots/installer-extras.png)

10. **Summary**: every choice on one page. The Disk page's confirmation already started the disk part, so the rows it fixed
    (Language, Keyboard, Time zone, Disk, Encryption, Layout, Font) say "Locked" and cannot be changed (Back stops at the Account
    page; the question before the disk work says so); the others can still be changed with Back. No box has to be ticked: that
    question was the confirmation. Install finishes the work, then Installing shows the progress and Done offers Restart now and
    Save the log. `--demo summary` shows the page in that state; test: `the_summary_marks_the_rows_the_disk_step_fixed`.
    `--demo summary-started` shows it while the system is still copied, `--demo installing`, `done` and `failed` (the copy
    stopped, no space left) the pages after Install: the lines the install program writes by then, taken in as its own are, but
    no program runs, Restart now does nothing and Save the log writes nothing
    (`the_sample_install_pages_are_what_a_real_install_shows` compares each with a stand-in program writing the same lines).
    On a laptop running on its battery a note above the choices says to plug in the charger first; Install does not wait on it,
    and the note goes within a few seconds of plugging in. It shows with a battery of the computer's own and no charger online in
    `/sys/class/power_supply` (`yggdrasil_conf::power_supply`, read every 4 seconds while it can show), so never on a desktop, on
    a laptop on its charger (by its own plug or USB-C), or for a wireless mouse's battery. The Disk page's question before the disk
    work shows the same note, as the disk is changed from there on; it waits on nothing either. `--demo summary-battery` and
    `disk-erase-battery` show it; tests: `a_laptop_on_its_battery_is_told_to_plug_in`,
    `the_battery_note_fits_in_the_question_and_leaves_the_keyboard_alone`,
    `on_battery_means_a_battery_of_its_own_and_no_charger`.

    ![The installer's Summary page, installing beside Windows](../assets/screenshots/installer-summary-beside.png)

    ![The Summary page while the system is still copied](../assets/screenshots/installer-summary-started.png)

    ![The Install click while updates are still on their way](../assets/screenshots/installer-summary-updates.png)

    ![Waiting for the updates](../assets/screenshots/installer-summary-updates-waiting.png)

    ![The Installing page](../assets/screenshots/installer-installing.png)

    ![The Done page](../assets/screenshots/installer-done.png)

    ![The page that says why it couldn't be installed (sample)](../assets/screenshots/installer-failed.png)

## yggdrasil-install-system

It partitions (the
whole disk: a 1 GiB EFI partition (2 GiB on systemd-boot) and the rest; or the partitions chosen by hand), encrypts with LUKS2, if asked, / and
every other partition that it formats (one password, typed in GRUB, or on systemd-boot at the start-up image's prompt; "The other encrypted
partitions", below), makes btrfs with the subvolumes `@`, `@home`, `@cache`, `@log` (ext4 or XFS by hand),
copies the medium's system, sets up language, keyboard, time zone, the computer's name and the account (an administrator
through sudo; root stays locked), switches on greetd, builds the start-up image and installs the boot loader: GRUB, or
systemd-boot for an OS whose integration file names it ("On systemd-boot", below). The networks joined in the live session (NetworkManager's
`/etc/NetworkManager/system-connections`, the Wi-Fi with its password) go to the new system as they are, so it is online at its first
start (as Calamares' networkcfg does): the folder root's alone (0700), each file 0600, plain files only (a link is
never followed), and a profile only the live account could use (`permissions=user:live:;`) becomes the new account's; the log says
how many, never a network's name. The live system's /dev and /run/udev are bound into the new system one way
only, in one call (`mount --rbind --make-rslave`), and the cleanup makes everything under the new system a slave before
`umount -R` (and unmounts nothing if it cannot): unmounting the new system must never unmount the live system's /dev/pts or
/dev/shm. The new system itself is mounted in a mount namespace of the install program's own, which only the programs it
starts share, so no sandboxed service of the live system, started before the install or during it, gets a copy that would
keep it mounted, and its encryption open, after the install; the cleanup writes its file systems to the disks first, and a
WARN line says when an encryption it opened stays open until the restart. What belongs to the OS comes from the same
integration file and
`/etc/os-release`; every key is optional:

| Key | What it is | Without it |
| --- | --- | --- |
| `name` | the OS's name in messages, the boot menu, the EFI entry and the disk labels | `NAME` in os-release, less " OS" |
| `medium` | the squashfs to copy | `/run/archiso/bootmnt/<ID>/x86_64/airootfs.sfs` (`ID` from os-release, archiso's `install_dir`); when archiso copied it into memory at boot (`copytoram`) and unmounted the stick, `/run/archiso/copytoram/airootfs.sfs`, and the stick is still kept off the disk list (found by `archisosearchuuid`) |
| `cleanup` | a program run inside the new system first, taking away what belongs to the live medium (its account, its automatic sign-in, its no-password rules); a failure stops the install, a `WARNING:` line in its output becomes a note. While it runs, the start-up image's pacman hook is masked (below) | a warning: the new system keeps them |
| `finish` | a program run inside the new system last; a failure stops the install, a `WARNING:` line in its output becomes a note | nothing |
| `boot_loader` | `systemd-boot`: the system starts through systemd-boot and unified kernel images ("On systemd-boot", below); any other value is GRUB | GRUB |
| `boot_menu_theme` | a program run inside after the plain boot menu is written (GRUB only) | the plain menu |
| `kernel_options` | the kernel's options: in GRUB's settings, or on systemd-boot the start of `/etc/kernel/cmdline` | `quiet` |
| `groups` | the account's groups (those the system has) | users, lp, video, network, storage, wheel, audio, kvm |
| `reserved_logins` | account names not offered, beyond every account the medium already has and root, live and greeter | |
| `min_size_gb` | the smallest disk | 30 |
| `browsers`, `extras` | the lists for the Browsers and optional-parts pages (below; the window reads them too) | no such page |
| `prefetch` | `yes`: the window runs `COMMAND --prefetch` (with pkexec) while the person chooses, once online (below) | nothing is fetched beforehand |
| `updates` | `yes`: while the install goes on, the updates since the medium was made are fetched onto the new disk (below) and installed as soon as all of them are in, or not at all | no updates are fetched |
| `check_medium` | `yes`: the window runs `COMMAND --check-medium` (with pkexec) as it opens: the medium's image is read and checked while the person chooses (below) | the medium is not checked |
| `graphics` | a program and its arguments that says which driver each graphics chip of this computer will get. The window runs it as it opens, as the live user, and it only looks. Each line it writes is a chip, for the Summary's Graphics line ("NVIDIA, driver nvidia-open"); a line that begins with `NOTE:` is shown there as a note (a card that no driver is there for). When it ends with an error nothing is shown and the install's log says why | no Graphics line |
| `components` | what each optional part installs and switches on | |
| `first_login` | where chosen parts the medium lacks are written down (`{"user", "components"}`) for the OS's own first-login program | they are left for Agora |
| `base_packages` | the OS's base system: one package name a line, `#` comments (Labyrinth's `packages.base`). A part not chosen never takes one of these away, even when its component names it | a part not chosen takes all of its packages that no chosen part needs |
| `secure_boot` | `yes`: the install sets Secure Boot up where the computer allows it: its own keys (sbctl) with Microsoft's kept, everything the firmware starts signed (on GRUB a GRUB built for it, GRUB, the kernels and memtest; on systemd-boot its program, while the OS's `finish` program signs the unified kernel images and memtest), all of it looked at after that program, the keys enrolled at the new system's first start ("Secure Boot", below). The OS's image carries sbctl and no sbctl keys (`/var/lib/sbctl/keys`) | nothing of it, and the same with any other value, such as `no`: no sbctl program runs, the boot loader is installed as above and neither the window nor the log says anything of a set-up |
| `on_root` | mount points (`/home`, `/var`, `/srv`, `/opt`; space between) that get no partition of their own, since the OS's snapshots of / or its package database count on what is in them: Choose partitions does not list them, and a plan that names one is refused before anything is changed | each can have one |
| `boot_files_from_medium` | packages (names, space between) whose files in /boot the system image lacks and the install medium carries at the same path: copied from the medium and checked against the package's record (below) | such a package stays without its /boot files until its next update |

Paths are absolute, without `..`.

Its code is `packages/install-system` (see its README); `cargo test` there runs the install on a made-up computer in the test itself, with random
plans on one disk and on two (a refused plan runs nothing; no plan ever names a disk to a disk tool that it does not name itself).

## The pages

Welcome (language) → Appearance (the layout, and the font; below) → Network (joining one is the installer's own step; below) → Keyboard (first the arrangement: QWERTY, QWERTZ, AZERTY, Dvorak, Colemak or other alphabets; then the
layouts of that kind by name, Dvorak and Colemak being variants; the live session switches to the one chosen, so the box on the
page tries it) → Time zone (a world map with the zone bands, click your part of it, and a short list of about 80 friendly zones
grouped by UTC offset, searchable by city, country or offset: packages/tzpicker, the same picker as Settings'; the live system's
zone first, no location service asked) → Disk (the disk, then how: install beside Windows when the disk holds it, erase all of it, or choose partitions by hand; encryption on by default, with its password
twice; Next asks "Erase <model> (<size>) and install <OS>?" (beside Windows: "Install alongside Windows on <model> (<size>)?", or
"Shrink Windows and install alongside it on <model> (<size>)?" when Windows is shrunk to make room): confirmed, the disk is prepared, the system copied and the
start-up image built while the remaining pages are answered, their progress beside the buttons, and there is no way back to
the Disk page; closing the installer then leaves the disk erased (beside Windows: the new partition unfinished, Windows as it
was); below) → Your account (name,
account name made from it, computer's name, password twice) → Browsers (only when the OS offers a list: choose one or more,
and which is the default; none is allowed, with a note that Agora has them) → the optional parts (only when the OS offers some,
e.g. Labyrinth's AI and security: Sarina, Heimdall) → Summary (the choices; Install finishes from step 8) → Installing
(progress, what is being done, notes, errors; Save the log once it stopped) → Done (Restart now, Save the log; below). Next stays greyed out with the reason beside it until a page is complete (to a screen reader, the reason is Next's description;
"Screen readers" below).

### Disk

Each disk's row has its model and size and, under them, what tells it from another disk of the same model: its device, how it
is connected (lsblk's transport: NVMe, SATA, USB, ...), "removable" when it is, and what is on it, the biggest first and the small
system partitions after them: `/dev/nvme0n1 · NVMe · Windows (NTFS 400 GB), Recovery, EFI`. A partition is named by its label,
else by what its file system says (NTFS or BitLocker: Windows; ext4, btrfs, XFS and the like: Linux; LUKS: Encrypted; APFS:
macOS; FAT and exFAT: Data), with the file system and size; a recovery partition is told by its type (Windows' on GPT, 0x27 on MBR), and
where the type is not known an NTFS partition labelled "recovery" or an unlabelled one under 2 GB is one; the EFI partition and swap are named alone; a partition without a file system under 1 GB (the reserved
partition Windows makes) is left out, a bigger one is "unknown data". A disk with nothing on it is "empty".

How to install is chosen for the person only on an empty disk (Erase). When the disk holds anything (Windows, BitLocker,
another system, data), no way to install is chosen, the page says what the disk holds, and Next waits ("Choose how to install": the page
shows the ways, so they are not listed a second time).
Choosing another disk starts over; partitions by hand can go on more than one ("Partitions on more than one disk", below).

**Install alongside Windows** (YGG-66) is the first way to install when the chosen disk holds Windows: a GPT
disk with an EFI partition and an NTFS partition that is not only Windows' recovery partition, or a BitLocker one (what lsblk
shows the live user; a Windows started the old way, from an MBR disk without an EFI partition, is not offered it). The new
system goes into the largest free space on the disk (on MiB boundaries, as the install program counts it), on GRUB as one
partition for / (btrfs, encrypted when encryption is on; no swap, as Erase makes it; on systemd-boot a boot partition comes
before it, below), and Windows' EFI partition is used as it is (its free space checked as for any kept EFI partition,
below). Nothing on the disk is deleted or formatted; on GRUB the only file written on the EFI partition is GRUB's own. It is
a manual plan made for the person, so the install program runs it as it runs one
chosen by hand. The button's description says what it does ("Labyrinth OS will use the 530 GB of free space.
Windows and your files stay as they are"), the page says it again once chosen, with how each of the two starts ("Each time your
computer starts, you can choose Labyrinth OS or Windows."), and the question before the disk work and the Summary's "Changes to the
disk" start with the same line. The question also says where the boot menu goes, and the Summary names that partition. Windows is then in the new system's boot menu ("Windows in the boot menu", below). The free
space needed is what Erase needs of a whole disk (the OS's `min_size_gb`, 30 GB by default, and never less than the 20 GB /
needs). On systemd-boot the free space holds a 1 GiB boot partition (`/boot`, FAT, for the start-up images) first and /
after it, so 1 GiB more is needed; systemd-boot's program, its `loader/loader.conf` and `loader/entries.srel` are what the
install writes on Windows' EFI partition, after the Install click (step 9, "On systemd-boot", below). The line on the page
says "A 1 GB boot partition is created, too. To choose Windows, hold the space bar while your computer starts.", and the question
before the disk work says "A 1 GB boot partition and the new partition are created right away, ... The boot loader goes on the EFI
partition that Windows uses, next to Windows' own, when you click Install." `--demo disk-beside` shows it chosen,
`--demo summary-beside` its Summary. Tests:
`install_beside_windows_is_offered_only_for_a_disk_that_holds_windows` (sample disks and `--disks` output: Windows, BitLocker,
an MBR Windows, NTFS without an EFI partition, an NTFS stick, a recovery partition alone, Linux, empty),
`beside_windows_the_plan_takes_the_largest_free_space_and_the_install_accepts_it` (the plan passes the install program's own
checks, `check_plan` and `manual_fits`), `beside_windows_the_page_the_question_and_the_summary_say_what_happens`,
`beside_windows_on_systemd_boot_a_boot_partition_comes_first`, and in install-system's `beside.rs`,
`the_largest_free_space_on_mib_boundaries_and_big_enough` and `with_systemd_boot_the_free_space_also_holds_the_boot_partition`. An NTFS data partition beside an EFI
partition counts as Windows too (lsblk tells the live user no more); the boot menu entry is only written when Windows' boot
manager is on the EFI partition.

![The Disk page: beside Windows, in the light style](../assets/screenshots/installer-disk-beside-light.png)

![The Summary page, installing beside Windows, in the light style](../assets/screenshots/installer-summary-beside-light.png)

**Too little free space beside Windows** (YGG-274): Install alongside Windows stays offered, its description says how much is
needed and how much there is, Next waits ("Not enough free space"),
and a panel on the page says the same two sizes and how to make room in Windows: turn off Fast Startup (Control Panel > Power Options > Choose
what the power buttons do) and hibernation (`powercfg /h off`, as administrator), so that Windows closes its disk fully; then in
Disk Management right-click C:, choose Shrink Volume and enter at least the number of MB it names (30800 for 30 GB: a little more than
needed, since the free space is counted from one whole MB to another); then start
from the USB stick again. The panel shows also with Choose partitions, and not once Erase the disk is chosen. Where the
installer can shrink Windows itself (next paragraph) it does that instead; the panel stays for BitLocker, for a Windows it
refuses to shrink (the reason above the steps) and while Windows' partition has not been read. `--demo disk-beside-full` and
`--demo disk-manual-full` show it (the sample Windows taking all of the disk but 5 GB); tested by
`too_little_room_beside_windows_says_how_to_make_it_in_windows`.

![The Disk page: too little free space beside Windows, and how to make room there](../assets/screenshots/installer-disk-beside-full.png)

![The same in the light style](../assets/screenshots/installer-disk-beside-full-light.png)

**Whether Windows is there at all** (YGG-311). The live user sees only the partitions, and an NTFS partition of data beside an EFI
partition looks like Windows. So the window asks the install program to read such a disk as root (`pkexec COMMAND --probe
DISK`, below) as soon as it is chosen: without `\EFI\Microsoft\Boot\bootmgfw.efi` on the EFI partition, Install alongside Windows
is not offered and the partition is told as "Data (NTFS 400 GB)". When it was chosen before the answer came, Next waits
("Checking if Windows is on this disk"), then says "Windows isn't on this disk. Choose how to install". An EFI partition
that cannot be read leaves the choice as the partitions look.

**Windows shrunk to make room** (YGG-309). With too little free space beside an unencrypted Windows, the
window asks the install program to read the disk as root (`pkexec COMMAND --probe DISK`, on a thread of its own: "Checking
if the Windows C: drive can be shrunk to make room…" with a spinner, Next waiting) as soon as the disk is chosen and Install alongside
Windows is chosen or no way is chosen yet. Windows' C: is its NTFS partition with a `Windows` folder at its root (else the
largest NTFS partition of Windows'). When nothing stands against it, Install alongside Windows shrinks C:: the page says what is
shrunk and why ("There isn't enough free space, so the Windows C: drive (/dev/nvme0n1p3, 925 GB, 180 GB used) will be made
smaller. Your Windows files are kept, and at least 20 GB or 10% of the drive stays free."), and a slider "Space for Labyrinth
OS", as wide as the page, and a field beside it to type the size in set the room in whole GB (the arrow keys step 1 GB in both,
Page Up and Page Down 10), from what installing beside Windows needs (the OS's `min_size_gb`) to the most Windows can give,
half of that to start with. The new system goes into the room made between C:'s new end and the next partition (Windows'
recovery partition, usually), laid out as for free space (one / partition, Windows' EFI partition kept). The button's
description, the slider's description, the line on the page, the question before the disk work and the Summary's first change
all say the same: "The Windows C: drive goes from 925 GB to 600 GB, and Labyrinth OS gets 325 GB. Windows will check its disk the
next time it starts". The question's button is "Shrink Windows and install", the Summary's changes to the disk list it first,
and the Done page says that Windows checks its disk the next time it starts and to
let it finish.

![The Disk page: Windows' C: shrunk to make room, with the slider for how much](../assets/screenshots/installer-disk-beside-shrink.png)

![The same in the light style](../assets/screenshots/installer-disk-beside-shrink-light.png)

How much Windows keeps: its used space and 20 GB free, or a tenth of its new size free, whichever is more (a Windows feature
update asks for about 20 GB free, and NTFS slows and fragments when nearly full), and never less than the smallest size
ntfsresize allows; on MiB boundaries. Windows is not shrunk, and the panel on making room in Windows says why first (its Fast
Startup steps once: after a reason that gives them, it goes on "You can also make room in Windows yourself"), when:

- Windows is hibernated or was shut down with Fast Startup on: its `hiberfil.sys` is shorter than 4 KiB or starts with `hibr`
  or `HIBR` ("Windows is hibernated or was shut down with Fast Startup on, so its disk is still in use. In Windows, turn off
  Fast Startup ... and hibernation (powercfg /h off, as an administrator), shut down Windows, then start from this USB stick
  again");
- its journal (`$LogFile`) is version 2.0, metadata Windows keeps for a fast start ("Windows kept its disk open for a fast start
  (Fast Startup). ..."), or open and not marked clean ("Windows wasn't shut down properly. Start Windows, shut it down, then
  start from this USB stick again");
- Windows marked it to be checked (ntfsresize: "Volume is scheduled for check"; "Start Windows, let it check its disk, shut it
  down, then start from this USB stick again");
- it is mounted, ntfsresize cannot read it (its own words), or Windows cannot give as much as installing beside it needs
  ("The Windows C: drive can free up at most 9.1 GB. Windows uses 440 GB of it, and 20 GB or 10% of it stays free");
- the read as root failed ("Couldn't check the Windows C: drive (administrator permission wasn't given)"); Refresh reads
  it again.

The first two are libntfs-3g's own rules, which ntfs-3g applies before it mounts a partition for writing (ntfsresize does not
look at either: it opens the partition the way forensic tools do). The journal's restart pages are checked field by field as
libntfs-3g checks them (page sizes, version, update sequence, restart area, client lists), the newer of the two counting.
BitLocker is never read: the steps in Windows (above) stay its way. `--demo disk-beside-shrink`, `disk-beside-shrink-ask` (the
question), `summary-beside-shrink` and `disk-beside-refused` (Windows hibernated) show it. Tests: in the window,
`beside_windows_shrinks_c_and_says_so_everywhere` (the plan passes the install program's `check_plan` and `manual_fits` against
the disk as root reads it), `the_shrink_is_offered_only_for_an_unencrypted_windows_without_room` and
`what_root_read_goes_into_the_listed_disk`; in partitions.rs `beside_windows_shrinks_it_when_there_is_too_little_room`; the
install program's below ("Windows' partition shrunk").

**Windows shrunk among the partitions** (YGG-314). Choose partitions offers the same on Windows' C:, also when there is free
space already: the disk is read as root then too, and what stands against the shrink is said there with the words above. "Shrink
Windows" takes half of what it can give at first; then "Size of Windows", a slider and a field, sets it in whole GB, from what
Windows has to keep to its size now, or to where a partition made in the room begins. The room is free space in the list, for
partitions as anywhere else. While it is shrunk it has no "Use as". "Keep Windows at its current size" undoes it, and takes the new
partitions with it that lie in its place, as "Undo deleting" does. The question before the disk work begins with it, the Summary
lists it first, and the Done page says that Windows checks its disk. `--demo disk-manual-shrink` shows it; tests:
`windows_is_shrunk_among_the_partitions_chosen_by_hand` (with the install program's own checks of the plan),
`a_shrink_by_hand_keeps_its_limits_and_its_undoing_leaves_no_overlap`, and the way there by keyboard in
`the_keyboard_is_not_lost_with_what_goes_away`.

**Partitions on more than one disk** (YGG-310). With more than one disk in the computer, Choose partitions shows a choice of
the disks above the partitions, "Partitions on", each with what it is used for so far ("Sample SSD 512GB, 477 GB · /boot/efi, /");
what was chosen on one stays while another is shown. So the system can go on one disk and /home on another, or the EFI partition on another
disk than /. A disk too small for the system can hold the rest. A mount point has one partition on all disks, the one chosen last (swap may have several). A disk with nothing chosen on
it is left alone, and neither the question nor the Summary names it.

- *The EFI partition* may be on any of the disks; the firmware's boot entry names the one it is on. On systemd-boot a boot partition (/boot)
  has to be on the same disk as the EFI partition, where systemd-boot looks for it.
- *What is said before anything is changed.* The question behind Next names every disk that is changed or used, by its model, size and
  device, with what is done on each under it, and says that the system needs all it has partitions on to start; a disk that can be unplugged (USB,
  or removable) is named, in amber on the page. The Summary, which comes after the disk work has begun, lists the same under "Changes to the disks".
- *Encryption*, as with one disk, is for every partition that is formatted, swap too, but for the EFI partition and /boot. One that is kept without
  encryption stays unencrypted; the page says in amber which, and so does the Summary's "Encryption". An encrypted one is kept encrypted, with its password typed (below).
- *Erase the disk* is always the one disk chosen at the top. "New partition table" is for the disk shown.
- *When it fails.* Step 1 looks at every disk before the first is changed (below), so a disk that is missing, read-only or in use, a partition
  that cannot be used as it is (an encrypted one without its password, below, or one with Windows' file system as /home) and an old partition table that cannot take
  the change stop the install with nothing changed. When a disk fails after that, while it is partitioned, encrypted, formatted or mounted, the
  install ends, and the reason names it and says whether the others were already changed; nothing is undone. Back then reads the disks again and the partitions are chosen anew.
- *Refresh* keeps the choices on the disks that are as they were. What was chosen on a disk that was taken out, or that is another one now under the
  same name, is gone, and the page says so. With Erase or Install alongside Windows, another disk under the chosen one's name starts over as one just
  clicked does. It waits while step 1 runs.
- *Without one of its disks* the installed system does not start as usual: its emergency screen says so (the OS's own words, Labyrinth's names a disk taken out).

`--demo disk-two`, `disk-two-ask` and `summary-two` show the pages. Tests: `partitions_chosen_on_two_disks_are_installed_and_told` (with the
install program's own checks of the plan), `what_is_not_encrypted_is_said`, `a_disk_that_can_be_unplugged_is_named`,
`the_partitions_are_chosen_anew_after_a_failure_that_may_have_changed_them`, `erasing_stays_with_the_chosen_disk`,
`choices_do_not_move_to_another_disk_of_the_same_name`, `a_way_to_install_does_not_move_to_another_disk_of_the_same_name`, and in `partitions.rs` from
`a_layout_goes_across_two_disks` on.

**BitLocker.** When any disk has a BitLocker partition (lsblk's file system `BitLocker`: Windows' BitLocker, and the Device
Encryption of Windows Home), the Disk page says in amber, on a panel of its own, to save Windows' recovery key somewhere other
than the computer before going on: installing beside Windows, or changing start-up settings such as Secure Boot or the boot
order, can make Windows ask for that key at its next start, and without it Windows and its files cannot be opened. It says
where the key is: the Microsoft account's recovery-key page (aka.ms/myrecoverykey), or in Windows, Manage BitLocker > Back up
your recovery key. It is a warning: Next does not wait on it. The question before the disk work says it again when the disk
with BitLocker is the one chosen, erased or changed by hand. Tested on the sample disks (`--demo disk-bitlocker` and
`disk-bitlocker-erase` show it) through the accessibility tree of the page and of the question
(`the_bitlocker_recovery_key_note_where_windows_is_encrypted`).

**No disk found.** When the list of disks is read and is empty, the page says why that is likely on a computer sold with
Windows: its firmware keeps the drive behind "RAID On", Intel RST or VMD, where Linux cannot see it. It names the switch (the
storage mode to AHCI, VMD off) and, for a Windows that is to stay, the step before it, since Windows set up under RAID does not
start after the switch otherwise: `bcdedit /set {current} safeboot minimal` in Windows, the switch, one start in Safe Mode,
`bcdedit /deletevalue {current} safeboot`; with BitLocker, the recovery key first. "Refresh" stays, and Next waits. A list
that could not be read at all says only that. `--demo disk-none` shows it
(`no_disk_found_names_the_ahci_switch_and_what_windows_needs_first`).

**An EFI partition kept as it is** (Windows' own, often 100 MB) needs free space, not a size: 18 MB free on its FAT file
system, 2 MB for GRUB's EFI program (`EFI/<OS>/grubx64.efi`, the only file the install writes on a kept EFI partition: GRUB 2.16
builds it at 360 KiB, 656 KiB with the LUKS2 modules, 1.14 MiB with every module it could take in) and 16 MB left free after it,
since the system already there updates its own start-up files on it (Windows asks for 13 to 15 MB free there for its feature
updates, which otherwise fail with 0xc1900104 or 0x800f0922). The free space is counted in the partition's FAT (FAT12, FAT16 or
FAT32: `install-system/src/esp.rs`), which only root can read: the window, as the live user, says under the partition that
18 MB free is needed and is checked as the install starts, and step 1 checks it before anything on the disk changes ("the EFI
partition /dev/nvme0n1p1 has 12 MB free, but installing next to what's on it needs 18 MB free ..."; Back on the error returns to
the Disk page). Where the free space is known the window refuses too, with the same words. One whose FAT cannot be read is
used only when it is at least 260 MB. An EFI partition formatted or made for the install needs 260 MB (FAT32 on a disk with
4 KiB sectors needs 256 MiB and its FATs); the one Erase makes is 1 GiB, 2 GiB on systemd-boot, where it holds the start-up
images too. On systemd-boot a kept EFI partition takes systemd-boot's program instead of GRUB's (157 KiB in systemd 262), its
`loader/loader.conf` and `loader/entries.srel`, and (from the first systemd-boot update on) bootctl's backup of the program it
replaced (`EFI/systemd/systemd-boot-fallbackx64.efi`, as large: step 7), within the same 18 MB (the refusal then says "2 MB for
the boot loader"); the start-up images go on a boot partition (`/boot`)
beside it, which such a plan needs (the manual plan, below). The count was
checked against mkfs.fat and mtools: on a 100 MiB FAT32 with 1 KiB clusters and about 36 MB of Windows-like files (255 files
and folders) it read 66,432,000 bytes free, as `mdir` and `fsck.fat -n` did; with 46 MiB of firmware updates added, 18,196,480
(refused); and the same as both on FAT16, FAT12 and a FAT32 with 4 KiB sectors. Tests: `free_space_counted_in_the_fat`,
`what_is_not_a_fat_is_not_read`, `a_kept_efi_partition_needs_room_for_grub_and_for_the_system_already_there`,
`windows_own_100_mb_efi_partition_is_kept_when_it_has_room` (`manual_fits` with Windows' 100 MB EFI partition, its usual
contents and too much on it), `windows_own_100_mb_efi_partition_is_used_when_it_has_room` (the whole program on the made-up
computer: installed, or stopped in step 1 with nothing changed) and, in the window, `a_small_efi_partition_kept_by_its_free_space`.

The erase question shows the same line under its title. For a screen reader it is a dialog named after its question, and its
buttons sit right-aligned with Cancel first, which has the keyboard as the question opens, not the button that erases. Checked by the
installer's tests on sample disks (Windows, BitLocker, empty, Linux, encrypted Linux with swap, a USB stick) and on the
accessibility tree of the dialog (`the_erase_question_is_a_named_dialog_and_tab_reaches_cancel_first`).

### Your account

The page checks the account with the install program's own check (`install_system::plan::account_problem`, the one that
checks the plan), so a name the page lets through is not refused after the disk was prepared: the account name's pattern;
root, live and greeter; the OS's `reserved_logins` (Labyrinth: sarina, heimdall), read from its integration file as the
install program reads it; every account the system's account database has (getpwnam, the same function the install program
calls: on the live medium these are the image's accounts, which the new system has too, and the install program asks the
live system's database as well, never the copied one); a password without line breaks; a full name without `:`; the
computer's name. What is wrong with a field shows in amber right under it, the field outlined in the same amber, and beside
Next, which stays greyed out (the topmost one, when several fields have something). Each field is checked on its own, so one
field's fault does not hide another's. A page just opened marks nothing: a field is marked once something is typed in it, or
once it was left empty ("Enter your name", "The account needs a password"); an account name that the full name gives no letters
for is marked at once. Enter goes from a field to the next one, and in the last one it is Next: the Browsers page opens when all of it
is sound, and otherwise every field says what it still needs and the first of those has the keyboard
(`enter_goes_through_the_account_page_and_on_only_when_it_is_complete`). The Disk page's encryption password is marked the same way
(at least 8 characters; the two the same), and what a
layout by hand still misses ("Choose a partition for /, the system") is in amber right under the list of partitions.
`--demo error-account-passwords-differ` shows a second password that is not the same. Tests:
`what_is_wrong_with_a_field_is_under_it_in_amber_and_the_field_is_marked` (every message of both pages: its colour, its place
under the field, the outline and the description), `a_field_is_marked_once_left_and_typing_goes_on_under_a_new_message`,
`what_the_partitions_miss_is_under_their_list`. The answer for an account name is kept, so the database is asked once per name,
not every frame. Tested on
`--demo account` (whose sample OS reserves sarina and heimdall): "sarina", "root", "live" and an account the system has are
refused with the reason under the field, and the install program's check of the page's plan says the same
(`the_account_page_refuses_what_the_install_would`); the shared check's rules: `the_account_check_the_window_shares`.

### Appearance

**Layout**: macOS-style (the top bar and the dock, the default) or Windows-style (one taskbar), each a card with a small
picture of it, the same cards as Settings > Appearance > Layout. The plan carries `"layout": "windows"` when Windows-style is
chosen (nothing for the default), and the summary has a Layout line. The install program writes it into the new account's
`~/.config/yggdrasil/panel.conf` (`layout = windows`, the rest of the file the defaults), owned by the account, right after
making the account, in the home the new system's `/etc/passwd` gives it; with macOS-style it writes no file. Settings > Appearance changes it later (APPS_SETTINGS.md).

**Font**: the system font, chosen early so the rest of the installer can be read in it: the fonts for text and for code and terminals
from yggdrasil-conf's list (Atkinson Hyperlegible, the default, Atkinson Hyperlegible Next, Lexend, OpenDyslexic, Noto Sans;
Atkinson Hyperlegible Mono, the default, OpenDyslexic Mono, Noto Sans Mono), only those the medium has, each as a card with its name, a line of text in it
and a short note on what it was made for. Clicking one switches the installer's own window to it at once (the live system's
setting is not changed). The fonts are left out when the medium has nothing besides the defaults (the page then offers the
layout alone). The plan carries `"font": id` and `"font_mono": id` (left out for the defaults), and the summary has a Font line. The install program writes
the computer's fontconfig file, `/etc/fonts/conf.d/56-yggdrasil-font.conf`, which the login screen and the new account use;
Settings > Appearance > Fonts changes it later (APPS_SETTINGS.md). With the defaults it writes no file: yggdrasil-theme's
`58-yggdrasil-default-font.conf` gives Atkinson Hyperlegible and its Mono.

### Network

The wired connection when a cable is in, and the Wi-Fi networks in range (name, signal bars, a lock for a secured one, the
connected one marked, Scan again). Choosing a secured network opens a password box under it; Join hands the password to
NetworkManager in a D-Bus message (AddAndActivateConnection, through `packages/netjoin`, the same code as Settings' Wi-Fi join),
never on a command line, and shows the progress and the outcome: a wrong password says so, and the profile it made is deleted
again. A password of a length no WPA or WPA2 network has is told apart before NetworkManager is asked: "This password is too short.
Wi-Fi passwords have at least 8 characters.", or "This password is too long for a Wi-Fi network." The length is counted in bytes, 8 to
63 (or the 64 hex digits of a key), and a letter with an accent has two, so a short password with such letters is only said to be too
short, without a number. What was typed stays in the field then, to be put right. A network with WPA3 alone takes a password of any
length, so there nothing is refused beforehand.
These are NetworkManager's own rules, read from the real one (1.58.1) with WPA2, WPA3, mixed and hidden networks. It gives no
error for such a password: it makes the profile, and then asks for another one without a word of why,
so the join says it (`never_taken` in `packages/netjoin/src/join.rs`). Test:
`a_password_of_a_length_networkmanager_never_takes_is_named_so_and_nothing_else_is`, with a stand-in that answers as the real one did.
While a join with a password waits, NetworkManager asks nobody for another one: it asks the program that joins first, and that one says no
(`packages/netjoin/src/nobody.rs`, as nmcli does it). Without that a refused password would open the desktop's password box over the
page, and the page would wait for it.
A refused password says so under the password's field, which stays open to try another, marked as on the Account page (the message in
amber, the field outlined in the same amber) until something is typed in it, and the page scrolls to it; a password field left
empty asks for the network's password the same way. Enter goes from a hidden network's name to the password, and in the password's field
it joins. What belongs to no field (no Wi-Fi adapter, a network that did not answer in time) is said in red at the
end of the page. `--demo error-network-password-refused` shows a refused password, `--demo error-network-password-short` one that is too short; tests:
`a_refused_password_and_an_empty_hidden_name_are_marked_at_their_fields`, `a_network_is_joined_and_a_password_too_short_is_put_right`.

**At rest nothing is drawn.** The looks at the network, the charger and the drives the log can be saved on are made on a
thread of their own (`packages/installer/src/watching.rs`), which wakes the window only when a look finds something new (a
signal that fills another bar counts, a smaller change does not). The accent colour is read again only when the settings
changed. While the disk part runs, how far it is (`INFO`, `PROGRESS` and `UPDATES` lines) draws the window once a second at
most, and the footer names the step without a spinner. Tests: `the_window_is_woken_only_for_something_new_and_the_looks_end_with_it`,
`a_look_of_before_a_join_is_not_the_last_word`, `how_far_the_install_is_draws_the_window_once_a_second`.

An open network is joined with one click. Wi-Fi switched off has a Turn on button. The adapters and the list are read
with `nmcli -t` (read only) every 4 seconds while the page is open, so a USB Wi-Fi adapter plugged in meanwhile shows up with
its networks. With two Wi-Fi adapters the list is what either one hears (the page says so), and a join goes to the adapter
that hears the chosen network best.

Nothing on the page holds Next back. While offline, Next reads Skip, and the page says, in amber, that without a network the
system may not get everything it needs: drivers and software for the devices found (such as Razer and Corsair mice and keyboards),
browsers that are not on the medium, and the latest updates; they come once it is connected in Settings > Wi-Fi & network.

Whether the page is shown is decided as Welcome's Next is pressed, from NetworkManager's adapters right then (so the page never
disappears while on screen):

- online by cable: not shown;
- a cable in that NetworkManager is still connecting (getting an address): Welcome shows "Checking the network…" for up to
  5 seconds, then decides again (connected: not shown);
- no Wi-Fi adapter at all, cable or not: not shown (the page would have nothing to offer);
- otherwise shown.

Without the page Welcome goes straight to Keyboard and Back returns to Welcome. Pulling the cable later does not bring the
page back; going back to Welcome and on again decides anew. The summary always has a Network line ("Connected (wired)",
"Connected to … (Wi-Fi)", "Not connected"). While offline it repeats the amber note, adding "plug in a network cable or a USB
Wi-Fi adapter" when there is no Wi-Fi adapter. When a Wi-Fi adapter turns up after the page was skipped for want of one (a USB
adapter plugged in at the summary), the step comes back and the summary offers "Join a Wi-Fi network".

Below the list, **Hidden network…** opens a form for a network that does not broadcast its name: the name, the security (None,
or WPA/WPA2/WPA3 Personal) and the password. The profile is marked hidden (`802-11-wireless.hidden`), so NetworkManager asks
for the network by name, and it is activated without an access point in hand (`/` as the specific object); a refused one is
deleted like any other. A name left empty is asked for under its field, a password as above; a form just opened marks nothing.

**Hardware addresses (MAC).** For networks that reserve addresses or only let known ones in, the page shows each Wi-Fi
adapter's own address, labelled (built in, or USB with the adapter's name), with a Copy button, and the wired adapter's address
beside the wired state. The password and hidden-network forms show the address the network will see. NetworkManager's
configuration decides that (`wifi.cloned-mac-address` in a `[connection*]` section of NetworkManager.conf or conf.d, read the
way NetworkManager reads it: `yggdrasil-netjoin`'s `mac::private_wifi_address`). Without such a setting the network sees the
adapter's own address, and the forms show it. With one that gives each network a private address of its own (stable, random)
the address is only made as the computer joins, so the forms say so and offer **Use your computer's real address (for networks that
reserve or allow specific addresses)**: ticked, the new profile gets `cloned-mac-address=permanent` (on D-Bus,
`assigned-mac-address`) and the form shows the adapter's permanent address (`PermHwAddress`). Nothing else changes the OS's
default. Labyrinth's medium has such a setting (its security monitor, Heimdall, ships `wifi.cloned-mac-address=stable`), and
Heimdall's Wi-Fi guard also switches a profile with the real address back to a private one for the next connection on a network
it does not treat as home: the real address holds for the connection made here; for it to stay on the installed system, the
network is made a home network with the real address in Heimdall there (`sudo heimdall-wifi-guard trust --home --real-address`
while connected). Since Heimdall's trust levels, plain `sudo heimdall-wifi-guard trust` only makes a network
**trusted**: no "untrusted" notices, every protection kept, a private address. `trust --home` is a home network (the device list
and discovery on), and `heimdall-wifi-guard discoverable on|off` lets others on one network find this computer whatever its
level (the switch on the network's page in Settings > Wi-Fi & network). Heimdall's docs/WIFI_TRUST.md. The demo's addresses are
made up (`02:00:00:00:00:01`).

**A network that turns up later.** After the Network step every page up to the summary watches the adapters (the adapter list
only, every 4 seconds, no scan). A cable plugged in and connected needs nothing: the offline notes go and the summary's
Network line changes. A Wi-Fi adapter plugged in while offline (a USB one) brings a banner on the page: **Join a Wi-Fi
network** opens the Network step (shown again if it was skipped), and a join that works, or Next, returns to the page it came
from; **Not now** dismisses it. The summary has the same button while offline with Wi-Fi.

**Getting ready while choosing** (`prefetch = yes` in the integration). As soon as the computer is online, at whatever page,
the window runs `pkexec COMMAND --prefetch` with the choices as one line of JSON on its standard input (`{"browsers": [...],
"extras": [...]}`, as the plan names them), and the summary shows a quiet line ("Getting ready: 3 of 7 packages downloaded").
One run at a time: when the choices change and then stay put for 2 seconds, the running one is stopped (its standard input is
closed) and a new one starts once it has gone; what it already fetched stays. Going offline stops it, coming back online starts
it again, starting the install stops it, and nothing ever waits on it: if it fails, the install downloads as it always did.
What it does is the install program's (yggdrasil-install-system, below).

A network joined here is a NetworkManager profile of the live session, so yggdrasil-install-system copies it to the new system
with the others (above): the installed system is online at its first start. The live account needs NetworkManager's
permission to add and activate a profile without a password prompt; Labyrinth's live medium gives its live account (wheel)
every polkit action without a password (`49-live-nopasswd.rules`, removed by its clean-up), which covers it. USB Wi-Fi adapters
work with the kernel's own drivers and the firmware the OS carries (Labyrinth: docs/HARDWARE.md). `--demo network` shows the
page with made-up networks and joins nothing.

### Installing and Done: the log

The window keeps every line the install program writes, on standard output and on standard error (`stderr: ...`), with lines
of its own (`installer: ...`: its version and the OS, the program started, how it ended, why it stopped), in the order they
come. It is kept across tries (Back after a failure starts over, the log goes on) and held to 1 MiB in memory: the oldest lines
go first and the log then says how many, and a line is cut at 4 KiB. The plan is not in it: the passwords only go to the
program's standard input.

When the program ends without `DONE` or an `ERROR` line, the failure page says why from what it wrote on standard error: a
Rust panic's message and where it happened ("the installer stopped unexpectedly. It said: index out of bounds: ...
(src/install.rs:120:9)"), else pkexec's refusal (exit code 126 or 127: "administrator permission wasn't given"), else its last
line there. A panic inside the install itself is caught by the program and comes as `ERROR unexpected: ...`. The reason on the
failure page can be selected and copied. It is one sentence for a person, and what the program that failed wrote is under it, small, as
"Details: ..."; an error that is only such words ("mkfs.btrfs ... failed: ...") is named by the step it came in, "Something went wrong at step 4 of 10,
“...”". The log has all of it. The page has no progress bar and no step any more. Tests: `why_it_stopped_is_a_sentence_and_a_programs_words_are_its_details`,
`the_failure_page_says_it_once`.

"Save the log", on the failure page and on Done, lists where the log can go: the removable drives (USB, or a disk the kernel calls
removable, such as an SD card; `/sys/dev/block`), by their name, then the home folder (on the live system it is in memory until
the computer restarts). The list is read again every 2 seconds, so a drive plugged in while it is open shows up. A drive that is
open (mounted for writing, `/proc/self/mountinfo`) is written to as it is. One that is not (from lsblk, on a thread of its own;
FAT, exFAT, and NTFS) is opened with udisks2 when it is chosen and closed again after, and the page then says that it can be taken
out. The medium the system started from, the disk that is installed onto, and EFI partitions are not offered.
Clicking a place writes the whole log there as `installer.log`, or `installer-2.log` and so on when there is one (none is
overwritten, no link is followed), on a thread of its own and written through to the drive, so it can be taken out once the
page says "Saved as ...".

Tested with a stand-in for the program (a shell that reads the plan, says a step, writes a panic on standard error and exits
101, run as the window runs the real one): the failure page shows the panic's message and the button, the saved file holds the
standard output, standard error and window lines and not the plan's password, and a second save does not overwrite the first
(`a_panic_is_shown_and_the_log_with_standard_error_can_be_saved`); a panic read in today's and the older format
(`a_panic_is_read_from_standard_error`); the places from a sample mount table (`places_to_save_the_log`) and from
sample lsblk output (`drives_that_are_not_open_are_offered`), a drive opened and closed with a stand-in for udisksctl
(`a_drive_is_opened_for_the_log_and_closed_again`); the bounds
(`the_log_is_bounded`).

**Restart now** asks logind first whether a program keeps the computer on, such as an update of programs on the live system. Then
nothing restarts, and the page says what holds it and to press the button again when that is done; it says so too when the restart
was refused (`packages/installer/src/restart.rs`). It does not wait by itself. Tests:
`a_hold_is_named_and_nothing_restarts`, `the_sample_install_pages_are_what_a_real_install_shows`.

### Closing the window while it installs

From the Disk page's confirmation until the install program has ended, closing the window (its close button, Alt+F4, the
taskbar, also while it is minimized) does not close it at once. While the disk part runs, a question says what is happening
("Installing ... on Sample NVMe 1TB (932 GB): copying the system (step 5 of 10).") and that stopping leaves the disk
half-written: an erased disk holds no working system until the next install, and partitions changed by hand stay changed with
a new system on them that does not start. "Keep installing" has the keyboard (Escape and a click beside the question keep
installing too); "Stop and close" closes the install program's standard input, the way the program is told to stop (the
contract below): it then ends the copy at once, or stops before its next step (or at `READY`), says why and unmounts, and the window shows "Stopping installation" until the program has ended, then closes. When
the program has not ended 30 seconds later (still finishing a long step, or hung), the note says so, says what is left on the
disk (nothing changed yet in step 1; from step 2 the disk half-written as above, and perhaps still in use by the program) and
offers "Close anyway": the window closes and leaves the program running without it, and the note says to restart the computer
before installing again (a new window says while it still runs, below). Test, with a stand-in that ignores its standard input
closing: `a_stop_that_hangs_can_be_closed_anyway_after_a_while`. Once
Install sent the rest of the plan, nothing can tell the program to stop, and stopping it while it writes the boot menu could
leave the computer unable to start: the question then says it cannot be stopped now, offers only "Keep installing", and the
window stays. After a failure, while the program is still unmounting, the window closes as soon as it has ended. `--demo close`
shows the question during the copy. Tested with a stand-in for the install program (a shell that reads the first part, says
two steps, and stops as the real one does when its standard input closes), run as the window runs the real one: the close is
held back, the question says the step, Keep installing keeps it running, Stop and close closes its standard input, the
stopping note shows, a close meanwhile is held back too, and the window closes only after the program said why and ended
(`closing_during_the_disk_part_asks_and_stops_the_install_program_first`); after Install, and after a failure
(`closing_after_install_was_clicked_says_it_cannot_be_stopped`).

**A failure, and a power loss.** Step 1 only checks; the disk is first changed in step 2. The failure page says which it was:
a stop in step 2 may have come before or after the first change, so it says "The disk may already have been
erased ..." (the whole disk was to be erased) or "The disk may already have been changed ..." (beside Windows, or partitions
chosen by hand; "The disks ..." for several); from step 3 on, "The disk was already erased. What was on it is gone ..." or "The disk
was already changed ..."; each offers Back to try again; a stop in step 1 says "Nothing on the disk was
changed". A power loss or a pulled USB stick in steps 2 to 7 leaves the same:
a disk half written, with no working new system (partition changes already made stay made, and Windows' partition, if it was shrunk,
stays shrunk and is checked by Windows at its next start). The firmware's boot entries stay as they were until step 9 (an install
stopped before the Install click never writes them), so the computer starts what it started before, if that is still on the disk.
There is no resume: start the installer again from the medium and go through the pages once more; the disk is prepared from the
start, whatever the earlier try left on it. Test: `the_failure_page_says_whether_the_disk_was_already_changed`.

Only one installer window runs at a time: the first takes an exclusive lock on `yggdrasil-installer.lock` in the session's
runtime folder (`XDG_RUNTIME_DIR`) and writes its process id in it; the kernel lets go of the lock when that process ends,
however it ends. A second window says "The installer is already open" (an install may be under way in it) and offers "Show
it", which brings the first window to the front through the compositor (found by its process id) and closes the second, and
"Close"; when the first cannot be found it says to look for it among the open windows. Without a runtime folder there is no
lock; the screenshots' sample windows (`--demo`) take none, and `--demo already-running` shows the second window. Tested with
two tries in one process and with two processes, the holder then killed as a crash would end it, and the lock free at once
(`a_second_installer_finds_the_first_one_s_lock`, `the_lock_goes_with_the_process_that_held_it`), and the second window's
buttons (`a_second_installer_window_offers_the_first_one`).

That lock goes with the window, while the install program it started may still be working on the disk after the window was
killed. So the install program holds a lock of its own (YGG-299): an exclusive lock on `/run/yggdrasil-install-system.lock`
(root's, readable by all, its process id in it) for its whole run, let go by the kernel when it ends. A second install refuses
before anything runs ("another installation is already running (process N), possibly from an installer window that was closed.
Wait for it to finish, then open the installer again ..."), and so does `--preflight`, so the Disk page says it before the
question. A new installer window looks at the lock as it opens and, while an install runs, shows "An installation is still running"
instead of the installer: the install program goes on without its window and ends by itself; Refresh says when it has
ended; Close (`--demo still-installing` shows it). Tests: `a_second_install_refuses_while_the_first_runs` (two processes, the
holder then killed), `one_install_at_a_time_and_the_window_sees_it` (src/lock.rs) and the window's
`an_install_still_running_is_said_instead_of_starting`.

### With the keyboard alone

Every page can be used without a mouse. Whatever has the keyboard has the same ring around it, a line in the accent colour with a
little room between the two: buttons, fields, disks, Wi-Fi networks, partitions, layout and font cards, the lines of a list, drop-downs
and the window buttons. It is drawn in one place for the whole page (`packages/yggdrasil-ui/src/focus.rs`; the window buttons draw it
in `chrome.rs`), so nothing on a page can be without it, and the page scrolls to what has it, also after the window was made
smaller or the page grew above it (a larger font chosen), until I scroll away from it myself. A list that scrolls by itself moves only to its own lines. Pressing the mouse hides the ring until the next key.

- **Tab** goes through the page's own controls first, then Back, then Next, then Minimize, Maximize and Close; Shift+Tab the other
  way. A screen reader finds them in that order too.
- **A list** (languages, keyboards, time zones) is one stop, not one for each of its lines: the arrow keys, Page Up and Down, Home and
  End go through it, Enter or Space picks the line they are on. Going past a line picks nothing.
- **An open drop-down** closes when Tab goes on from it, so nothing under it is changed unseen. The arrow keys stay in it.
- **Page Up and Down** scroll the page, and a question longer than the window, where Tab has nothing to stop at (the Summary's
  list, a long note).
- **A page opens** with the keyboard where a person begins: the language chosen, the layout chosen, the first Wi-Fi network (Next
  when the computer is online already), the keyboard's arrangement, the time zone search, the disk chosen, "Your name", the first
  browser, the first optional part. What a button takes away with it (a partition removed, a network's form closed) hands the keyboard on
  to what is there now, never to nothing. Zoom out, greyed out at the whole map, hands it to Zoom in, and a hidden network without
  a password that could not be joined to its name.
- **Enter in a text field** goes to the next one. In the last one of the Account page it is Next, in a Wi-Fi password it joins, in the
  time zone search it picks the first zone found.
- **Enter never erases or installs by itself.** After the encryption password it only goes to Next and does not press it. The question
  before the disk work opens at Cancel, the question when the window is closed at Keep installing, and the Summary at Back:
  Install is pressed only by someone who went to it. Done and the failure page open at Save the log, so the key that wakes a dark
  screen restarts nothing. Enter and Space held down count once, so a key held a moment too long does not run through the pages.

Tests, all with made-up disks, partitions, networks and fonts (`packages/installer/src/keyboard.rs`):
`everything_the_keyboard_stops_at_shows_it` walks Tab through every page, its questions and its other states until it comes
round, in the dark, the light and both high contrast looks, and in windows of 620x520 (the smallest one), 1100x620, 1366x768 and
1920x1080 with the text at its normal size and at one and a half times that. It names the page and the control for each one that looks
the same with the keyboard as without it, is cut off or out of sight, or is greyed out; it checks the order and the first control
as well, and that a question keeps Tab and the arrow keys on its own buttons. A page that is not in its list does not compile.
`enter_erases_nothing_by_itself`, `enter_held_down_does_not_run_through_the_pages`,
`the_arrow_keys_go_through_a_list_and_enter_picks`, `the_keyboard_is_not_lost_with_what_goes_away`,
`a_failed_join_without_a_password_gives_the_keyboard_back`, `a_drop_down_closes_as_the_keyboard_leaves_it`,
`a_look_at_the_networks_takes_the_keyboard_from_nothing`, `a_page_that_grows_keeps_the_keyboard_in_sight` and
`the_small_windows_show_the_keyboard_too` are the rest.

The same file measures how the pages look, each of them in the window as it opens and with large text: `the_words_on_a_button_keep_away_from_its_edge`,
`a_question_has_room_around_its_words_and_answers`, `the_line_beside_back_keeps_away_from_its_ring`, `what_is_beside_a_control_is_level_with_it`
and `both_password_fields_of_the_disk_page_are_in_sight`.

### Screen readers

A screen reader (Orca, over AT-SPI) hears every page by name and state, also what the installer
draws by hand. On every page: the window "Install", the step it is on as "Step 3 of 10" (the bars in the window's top strip are only a
picture of it), and Next (or Skip, or Install) with, while it is greyed out, the reason as its description: the line beside it
on screen comes after the buttons, so the reason is heard on Next itself ("Choose how to install", "The passwords don't match", "Checking the network…"). Page by page:

- **Welcome** and **Keyboard**: the languages and the keyboards are lists, "Language" and "Keyboard layout", whose items are the
  lines, the one chosen selected. The keyboard's arrangement (QWERTY, QWERTZ, AZERTY, Dvorak, Colemak, other alphabets) is a
  choice of radio buttons, what each is for the description; the box to try the keyboard is "Try your keyboard here".
- **Appearance**: the two layouts are radio buttons; each font card is a radio button named after its font, its line about it
  the description, the one chosen checked (its name, sample and line are not read a second time).
- **Network**: each Wi-Fi network is a button named after it, "Secured, 3 of 4 bars" or "Connected, open, 2 of 4 bars" its
  description, expanded while its form is open under it; "Hidden network…" is a button too. In the form the name field is
  "Network name", the password field is named after what it asks ("Password for “NAME”"), what is wrong with either, shown under
  it, is its description, and the security is a choice of two radio buttons, the one chosen checked.
- **Time zone**: the search field is "Search time zones"; the list "Time zones" has the rows as items named after the zone,
  their UTC offset, cities and time now the description ("UTC-07:00 · Denver, Boise, ... · 14:05"), the zone chosen
  selected; the map's zoom buttons are "Zoom in" and "Zoom out" (greyed out when there is nothing to zoom out of). The map
  itself is for the pointer only: no Tab stop, nothing to a reader, since the list and the search do what it does. The
  picker is Settings' Date & time one (packages/tzpicker), so Settings has the same.
- **Disk**: each disk is a radio button named after its model and size ("Sample NVMe 1TB, 932 GB"), what tells it from another
  disk its description ("/dev/nvme0n1 · NVMe · Windows (NTFS 400 GB), Recovery, EFI"), the one chosen checked; one too small is
  greyed out and says so. Install alongside Windows, Erase the disk and Choose partitions are radio buttons, none checked until one
  is chosen. With Windows shrunk, the room for the new system is a slider "Space for Labyrinth OS" (its value and range in GB,
  what the shrink does its description); a reason Windows cannot be shrunk is in Install alongside Windows' description. The
  encryption password fields are "Encryption password" (what is wrong with it, then the keyboard warning, when there is one, its
  description) and "Confirm encryption password" (what is wrong with it its description). Install alongside Windows, when offered, is the first of the ways to install, what it does
  (or how much free space it needs) its description; the note on making room in Windows is a label. By hand, the pieces of the disk are the list "Partitions" (what the layout still misses its description), each item named after its
  device (or "New partition", "Free space") and size, what is on it and its use the description ("EFI system partition
  (FAT32), as /boot/efi, not formatted"), the one chosen selected; the drop-downs are combo boxes "Use as", "File system" and "File
  system if formatted", a new partition's size is "Size", and Windows' once shrunk the slider and the field "Size of Windows"
  (what the shrink does their description). The question before the disk work is a dialog named after it
  (above).
- **Your account**: each field is named after the label above it ("Your name", "Account name", "Computer name", "Password"),
  the second password "Confirm password"; what is wrong with a field, shown under it, is its description too.
- **Browsers** and the **optional parts**: each is a check box named after it, its note the description, checked when chosen;
  "Default browser", shown when more than one is chosen, is a radio button named after its browser ("Vivaldi as the default
  browser").
- **Installing**: a progress bar "Installing" with its value, the step and what it is doing as text; no step any more ("Step N
  of 10" ends with the Summary), as on **Done**. The question when the window is closed is a dialog named after it.

Nothing of this is built while no screen reader listens (egui builds no tree then). Proof: `tests/a11y/installer_a11y.sh`
(CI, the `compositor-headless` job) runs each `--demo` page (welcome, appearance, network, network-hidden,
error-network-password-refused, error-network-password-short, keyboard, timezone, disk, disk-manual, disk-erase, disk-erase-battery, disk-beside,
disk-beside-full, disk-beside-shrink, disk-beside-shrink-ask, disk-beside-refused, disk-manual-full, disk-manual-shrink, account,
error-account-passwords-differ, browsers, extras, summary, summary-beside, summary-beside-shrink, summary-battery,
summary-started, installing, done, failed, close, already-running) on Yggdrasil's compositor in its headless mode with an
accessibility bus of its own, reads the tree over AT-SPI as Orca does (`walk_atspi.py --states`) and checks that no entry,
password field, combo box, dialog or control is without a name and no node is "unknown", that "Step N of 10" is there with
the page's number (and not there on Installing, Done, a failure and the second window), that the chosen language, layout, fonts, security, keyboard, time zone, disk, way to install, partition,
browser and optional part are checked or selected, that a greyed-out Next says why, that Install alongside Windows says what it
does and the `-full` pages show how to make room in Windows, that the shrink's slider has its name, value and range (`walk_atspi.py
--states` prints `value=N range=MIN..MAX` for a slider) and a refused Windows says why, that the second password
that is not the same and a refused or too short Wi-Fi password say so in their description and on the page, and a hidden network's name once
it was left empty, not before; that the note to plug in the charger is on the Summary and in the question before the disk work
on a battery only; and that a reader's click on Firefox
checks it, on Erase the disk chooses it and lets Next go on, and on the second window's Show it is answered: 297 checks,
about a minute. The tree before this change had
the Wi-Fi rows, the font cards, the time zones and the map as unnamed "unknown" nodes, every field as `entry ""`, nothing
checked or selected and no step; the test fails with one name, one state, the step or Next's reason taken out. The same in the
installer's tests: every sample page in a whole window (`every_page_says_its_step_names_its_controls_and_what_is_chosen`), the
Account and Disk pages' fields and choices (`the_fields_are_named_and_the_choices_say_which_is_chosen`), the Network page
(`the_networks_and_the_form_are_named_for_screen_readers`), the partitions (`the_partitions_are_a_list_and_the_drop_downs_are_named`)
and the time zone picker (`the_list_search_and_zoom_are_named_and_the_map_is_left_out`). Not heard with Orca on a real session
yet.

## The contract with the OS's program

- `COMMAND --prefetch` (as root, when the integration says `prefetch = yes`) fetches beforehand what the install will
  download for the choices on the first line of its standard input, and stops when standard input is closed. The Rust
  program: the chosen browsers' packages the medium lacks and the repository packages of the chosen optional parts it lacks
  (with their dependencies), first with the medium's package lists (copied into a private database, each with its time), as
  the install's own `pacman -S` would get them; when the mirrors have moved on, with fresh lists (in the private database
  only: pacman asks with each copy's time, so it fetches every list the mirrors have a newer one of) and the updates, as its
  `pacman -Syu` fallback would. One package at a time (`pacman -Swdd`), one download at a time (its own pacman.conf with
  `ParallelDownloads = 1`), under `nice -n 19 ionice -c 3`, into `/run/yggdrasil-install/prefetch/pkg` (memory on the live
  medium), only when the packages fit with 256 MB to spare, and not on a metered connection. Told to stop, it ends the download under way at once. The live system's own package database is never
  written (the private one links its installed list read only), and nothing is installed. It says `PREFETCH done total` as
  each package is in, `DONE`, `STOPPED`, or `WARN`/`ERROR` with why (exit code 3: not done, the install downloads as usual).
  The window keeps what it writes on standard output and standard error in the installer's log (`prefetch: ...`, `prefetch
  stderr: ...`); a run that ends badly without a `WARN` or `ERROR` line (pkexec refused, a crash) gets its reason from how it
  ended and its standard error, on the Summary's line (`a_failure_keeps_standard_error_in_the_log_and_says_why`).
  The install copies what is there (plain package and signature files only, never a link or a half download) into the new
  system's `/var/cache/pacman/pkg` before its own pacman runs, which takes them (checking each signature, as always) instead
  of downloading them again.
- `COMMAND --updates` is started by the install itself (when the integration says `updates = yes`), once the new system's file
  systems are mounted at the end of step 4, and ended at the Install click or before a stopped install unmounts the disk. It fetches
  what `pacman -Su` and the chosen packages would take, with fresh lists, under `nice -n 19 ionice -c 3`, into the new
  system's `/var/cache/yggdrasil-install-updates`, with a private database and pacman.conf beside the packages and a private
  copy of the live system's keyring in `/run/yggdrasil-install/updates`. What is not complete by the Install click
  is deleted, unless an earlier set is ready: then that one goes in.
  - Its standard input has the choices on the first line, as for `--prefetch`, and a second line once step 6 is done: from then
    on the list is worked out against the new system's own package database, without what step 6 removed. When its standard
    input closes, it ends at once. A later line may have the choices again: the browsers and optional parts are chosen after the
    Disk page. The window sends them to the install as `{"stage": "choices", "browsers": [...], "extras": [...]}` before the
    whole plan, but only once the install has said an `UPDATES` line, so an older install program never gets a line it does not
    know. What they need more is fetched, too; meanwhile the updates that were ready stay ready. What `--prefetch` had already
    fetched is used, and the window does not run it while the updates are fetched. `hold` has it do nothing (it says so with the
    file `held` beside the packages) until `go on`: meanwhile the updates go in.
  - It runs in a process namespace of its own (`unshare --pid`). pacman's downloader and gpg-agent go on after a pacman that is
    ended, and would keep the new disk busy; in the namespace they end with it.
  - The keyring packages come first, and their keys go into the private keyring: a package signed with a key newer than the
    medium would otherwise fail its check. Then all others, the smallest first, at most ten and 128 MB at a time (a bigger
    package alone). At the end `pacman -Suw` checks all of them once more as one update.
  - It fetches nothing before the live system's keyring is made, without a network, on a metered connection, or when the packages do not fit
    with 2 GB to spare; until the end of step 6 the installed size of the live system counts as taken. A download that fails
    is tried three times, ten seconds apart.
  - It says `UPDATES n total bytes total_bytes` (packages and bytes that are in; also every two seconds while pacman loads),
    then `UPDATES READY` or `UPDATES OFF why`. The install says `UPDATES 0 0 0 0` when it starts it, and `UPDATES INSTALLED`
    once they are in the new system. The window shows how far they are on the Summary. When some are still missing at the
    Install click, it asks, and says how much is left and about how long that takes at the current speed (that of the last half minute), and **Wait
    for updates** or **Install now and update later**. While it waits, that second way stays open; the install begins
    by itself when they are ready or cannot be had. The install program notices nothing of it: it gets the whole plan later. The
    Done page says in one line whether they are in. `--demo summary-updates` and `summary-updates-waiting` show the question.
    Tests: `the_install_click_waits_for_updates_only_when_it_is_asked_to`, `enter_never_skips_the_updates`,
    `choices_made_later_are_fetched_too`.
  - After `UPDATES READY` the updates go into the new system: one `pacman -Su` with the fetched lists and the private keyring, in
    an empty network namespace, all of them or none. When the person is still at the pages after step 7, that happens at once,
    and the Install click has half a minute less to wait for. It takes nothing that can still be chosen: no browser is removed
    or added. The Summary then says that the updates are installed already. A click in the middle of it begins step 8 there, with
    how far it is; closing the window ends pacman and the install stops, as it does while it waits. On an EFI partition that is
    kept as it is, the updates wait for the click: their start-up files would lie beside another system's.
  - After the click, what was not chosen is removed, and the chosen browsers go in: with the updates when these are not in yet,
    else by a second `pacman -Su` with the same lists and nothing but the browsers fetched since. A browser that is not there
    yet, or whose packages do not go in, is downloaded as without updates. The packages of chosen optional parts, which are
    installed at the first login, stay in pacman's cache; the rest is deleted.
  - Afterwards every kernel's start-up image is checked: its kernel copy is the installed kernel, the image was made after the
    update, and a unified kernel image names that kernel's version (`.uname`). So is systemd-boot on an EFI partition made by
    this install, or GRUB's modules. pacman ends with 0 when one of its hooks fails, so its exit code says nothing about them.
    What does not fit is made once more as in step 7.
  - When pacman stops before its first change, the install goes on with the system as it is on the medium. When it breaks off
    after that, or the start-up files still do not fit, the new system is unmounted and steps 4 to 7 run again without the
    updates, with the partitions, the open encryption and the Secure Boot decision of the first time; an EFI partition that is
    kept stays as it is. Either way one line says that the updates are left for after the first start (a `WARN`; `UPDATES OFF they
    couldn't be installed: why` when the person is still at the pages or was told that they are in), and the window's
    progress stays in step 8. If something still has the disk mounted, or the medium cannot be read any more, the install stops
    with that reason before it formats anything. Tests: `the_updates_go_in_before_the_click`,
    `a_click_while_they_go_in_shows_how_far_they_are`, `closing_the_window_while_they_go_in_stops_the_install`,
    `a_kept_efi_partition_has_them_wait_for_the_click`, `updates_that_fail_before_the_click`,
    `a_click_or_a_closed_window_while_the_system_is_made_again`,
    `what_is_chosen_later_goes_in_after_the_click`, `it_holds_still_while_they_go_in`, and the window's
    `updates_that_are_in_before_the_click`.
- `COMMAND --check-medium` (as root, when the integration says `check_medium = yes`; the window starts it as it opens and
  closes its standard input when it closes, which stops it; what it writes on standard output and standard error goes into
  the installer's log as `check-medium: ...` and `check-medium stderr: ...`, and when it fails the Summary says why in a quiet
  line, "Couldn't check the USB stick. WHY. Installation continues without the check":
  `a_failed_check_of_the_medium_keeps_standard_error_and_says_why`) reads the image the install would copy and checks it against the
  checksum beside it (mkarchiso's `airootfs.sha512`, sha512sum's line). It reads only when the free memory (`MemAvailable`)
  holds the image and 2 GiB more, so the copy later reads the image from memory and the stick is read once; at nice 19 and in
  the idle I/O class (which only works under the BFQ scheduler: an OS sets that for its USB, SD card and optical drives on the
  live medium; Labyrinth's udev rule does). Its verdict goes to `/run/yggdrasil-install/medium` (a root-only folder): `running`,
  `good`, `bad`, `skipped (why)` or `stopped`, and it holds `/run/yggdrasil-install/medium.lock` while it reads. The install's
  first step waits for that lock (`INFO waiting for the check of the USB stick to finish`), then stops on `bad` before any
  program runs ("write the ISO to the stick again and start over"); with `good` it says so; anything else installs as before.
  A checksum on the same medium finds damage, not a forgery. When the copy (`unsquashfs`) fails and the image came from the
  stick without the check having found it whole (skipped, not run, or no check), the failure says first, in plain words, that
  the USB stick may be damaged or the image written incompletely (and, when the check was skipped for lack of memory, why it
  could not be checked), to write the ISO to the stick again, another stick if this one is old, after checking the ISO file
  against its published checksum, and then unsquashfs's own words; with a medium checked whole, or an image archiso copied
  into memory, it says unsquashfs's words alone (YGG-281, `a_failed_copy_from_an_unchecked_stick_says_it_may_be_damaged`). A disk that
  is full is no fault of the stick's: then it says that, whatever the check found (`a_copy_that_fills_the_disk_says_so`).
- `COMMAND --preflight` is the install's step 1 alone, changing nothing on any disk; the window asks it so that what step 1 would refuse is
  said before anything is agreed. With nothing on standard input and without root it checks only that the computer started with
  UEFI: `DONE`, or `ERROR your computer started without UEFI, and ...` (exit code 2); the window asks this as it opens and says it on
  the Welcome page, where Next waits. As root (`pkexec COMMAND --preflight`) with the plan or a two-part plan's first line on
  standard input it runs step 1's checks: UEFI, the image to copy, the check of the medium (waiting for it to finish, `ERROR` when
  the image is damaged), the disk (it exists, is big enough, nothing of it mounted for an erase), Windows' partition to be shrunk
  read again, a manual layout that fits in the room (on each of its disks), and that nothing holds a disk or partition it is to
  change or mount (an encrypted partition that an earlier try left open under one of the installer's names, and that nobody uses, is closed); `DONE`, or `ERROR why` (exit code 1). The Disk page's Next runs it on the
  plan the confirmation would send ("Checking your computer…" beside Next, or "Checking your computer: " and the check's latest
  `INFO` line once it wrote one; Back waits meanwhile); a refusal is said on the Disk page ("Couldn't start installing. ...", gone
  when another disk is chosen or Next is clicked again) and the question before the disk work does not open; a pass opens it,
  only while the Disk page is shown and the disk it checked is still the chosen one. Choosing another disk or way while it runs
  drops the check: its late answer opens nothing. Step 1 of the install still runs the same checks. Tests: `preflight_finds_what_step_1_finds_and_changes_nothing`
  (`tests/install.rs`: legacy boot, no root, a damaged medium, a mounted disk, a disk too small, a layout that does not fit, and that
  no disk tool runs) and, in the window with a stand-in program, `the_checks_of_step_1_come_before_the_erase_question` and
  `a_disk_check_answers_only_for_the_disk_and_page_it_was_asked_for`.
- Before the install's first download (a chosen browser the medium lacks), the new system's pacman gets the live system's
  package lists (`/var/lib/pacman/sync`, where an OS puts the lists its image was built from; mkarchiso removes them from the
  image; the `.db` and `.db.sig` files, each with its time) unless it has its own, and the live system's keyring
  (`/etc/pacman.d/gnupg`, folders and files with their modes, never the agent's sockets) once archiso's `pacman-init.service`
  is active, as it is minutes after the live start. Without it, a keyring is made in the new system (`pacman-key --init`,
  `--populate`). So `pacman -S` installs the browser from the medium's lists, with every signature checked, and the
  `pacman -Syu` fallback runs only when the mirrors have moved on; it fetches each list the mirrors have a newer one of
  (pacman asks with the file's time, so the copies keep the live system's: dated at the copy, every list would be "up to
  date"). One browser never brings all the updates on a metered connection (nor newer ones, when the updates are in already),
  when the person chose "Install now and update later" (the window's plan then has `"updates": false`), or when the updates were to go in and
  could not: it is left out, and a `WARN` says why and to get it from Agora after the first update
  (`a_browser_never_brings_updates_that_are_not_wanted`, `a_browser_does_not_bring_updates_after_they_were_tried`). Where the fallback worked, the install says `UPDATES
  INSTALLED`, and the last page that the updates are in. The lists are for the install's own downloads only (YGG-494): at the end of step 8, after the optional parts (the
  install's last pacman) and before the OS's last checks (whose snapshot would keep them), the lists at the places it copied
  them to go again, whether the fallback replaced some of them or not:
  `INFO package lists: removed again (the new system fetches its own)`. So the installed system has none, as a system that
  never fetched its own. They stay only when the fallback worked: then the new system has synced and its packages are up to
  date with its lists: `INFO package lists: the new system's own, fetched during the install`. A fallback that fetched lists
  and then failed (a conflict, a download, a signature from a key newer than the medium's keyring) leaves packages as old as
  the medium beside them, and `pacman -S` from such lists would be a partial upgrade. A list that cannot be removed is a
  `WARN` that says to run `sudo pacman -Syu` once, never a stop. What this leaves in the installed system is a contract
  ([CONTRACTS.md](CONTRACTS.md), "The new system's package lists"). Tests:
  `a_download_gets_the_package_lists_and_the_live_keyring`, `the_lists_of_a_pacman_syu_fallback_that_worked_stay`,
  `the_lists_of_a_pacman_syu_fallback_that_failed_go`, `no_internet_never_stops_the_install`,
  `package_lists_that_cannot_be_removed_are_a_warning`. With nothing to download, the new system's pacman stays as the image
  has it, without lists (its keyring is made at its first start; `nothing_to_download_leaves_pacman_as_the_image_has_it`).
- `COMMAND --disks` prints the disks it could install onto, as JSON: `[{"path", "size", "model", "removable", "transport",
  "big_enough", "sector", "table", "fstype", "label", "seen", "partitions": [{"path", "number", "start", "size", "fstype", "label",
  "efi", "mounted", "fs_free", "ntfs", "windows_boot", "extended_end"}], "free": [{"start", "size"}]}]` (bytes; the disk's own `fstype` and
  `label`: a file system, LUKS, LVM or RAID on the disk itself, without a partition table; `seen`: the disk as it is, for the plan, below;
  `extended_end`: where an MBR table's extended partition ends, which only root sees; `fs_free`: the free bytes on a FAT file system, null for others and where the
  partition cannot be read; `ntfs`, `windows_boot`: below). It runs as the live user (no root needed, so these four are null there)
  and never offers the live medium itself.
- `pkexec COMMAND --probe DISK` prints that one disk the same way, read as root, and changes nothing: `fs_free` read, for an EFI
  partition `windows_boot`: whether Windows' boot manager is on it (its FAT's folders read, nothing mounted), and for each NTFS partition `"ntfs": {"used", "min", "windows", "refused"}`: the bytes in use (ntfsresize's MB of 1,000,000), the
  smallest size ntfsresize allows, whether a `Windows` folder is at its root, and why it cannot be shrunk now (the reason in
  words, as above) or null. It runs `ntfsresize --info`, reads the first 4 KiB of `hiberfil.sys` and the first 128 KiB of the
  journal (`ntfscat`) and lists the root folder (`ntfsls`). Exit codes: 0, 1 not root, 2 not a disk it could install onto (the
  live medium itself, or no such disk). The window uses it for shrinking Windows; it also gives the window an EFI partition's
  free space before the install's step 1, which the check of a kept EFI partition can use.
- `pkexec COMMAND` with the choices as one JSON object on standard input does the install, so no password is ever on a command
  line (where any local user could read it):

  ```json
  {"disk": "/dev/nvme0n1", "mode": "erase", "encrypt": true, "encrypt_password": "...",
   "user": {"name": "Example User", "login": "example", "password": "..."},
   "hostname": "example-pc", "timezone": "Europe/Berlin", "locale": "de_DE.UTF-8", "keymap": "de", "keymap_variant": ""}
  ```

  Optional: `"font"` and `"font_mono"`, ids from yggdrasil-conf's font list (`atkinson-hyperlegible-next`,
  `opendyslexic-mono`, ...); any other value is refused ("unknown font chosen"). The file is written from the list, never from
  the plan's text. `"layout"`: `"macos"` or `"windows"` (anything else is refused: "unknown desktop layout chosen");
  `"windows"` writes the new account's panel.conf (`INFO desktop layout: Windows-style`) in the home the new system's
  `/etc/passwd` names, never an assumed `/home/<login>`; with no line for the account there, or a link anywhere on the way to
  its settings folder, nothing is written (`WARN`, the layout left as it is) and the install goes on.

  With partitions chosen by hand, `"mode": "manual"` and, on the chosen disk:

  ```json
  {"new_table": false, "delete": [4],
   "create": [{"id": "p1", "start": 512110190592, "size": 214748364800, "kind": "linux"}],
   "use": [{"part": "/dev/nvme0n1p1", "mount": "/boot/efi", "format": null},
           {"part": "new:p1", "mount": "/", "format": "btrfs"}]}
  ```

  `delete` comes first, then `create` (bytes, on MiB boundaries, in free space; `kind` linux, efi, xbootldr or swap), then `use`: mount points
  /, /home, /var, /srv, /opt, /boot/efi, /boot (systemd-boot only, below) and swap; `format` is the file system to make (btrfs, ext4, xfs; vfat for /boot/efi; swap)
  or null to keep what is there (never for /). Exactly one / (at least 20 GB) and one /boot/efi are needed: kept as it is, with
  18 MB free on its FAT (or, when that cannot be read, at least 260 MB big); formatted or new, at least 260 MB.
  `"seen"`, beside each `"disk"` and with `erase` too, is what `--disks` said of that disk. Step 1 refuses the plan, with nothing changed, when
  the disk under that name is another by then, or other partitions or file systems are on it: the names are given out anew as disks come and
  go. A plan typed by hand can leave it out (`a_disk_that_is_not_the_one_chosen_is_not_touched`).
  `new_table` is true or false (or left out); partition numbers are numbers, not true or false; the ids of new partitions are
  text.
  Partitions on further disks (YGG-310): `"disk"` is then the disk of /, the only one that has to be `min_size_gb` big, and
  `"more_disks"` lists the others with what is changed on each, `use` staying one list for all:

  ```json
  {"disk": "/dev/nvme0n1", "more_disks": [{"disk": "/dev/sda", "new_table": true, "delete": [],
    "create": [{"id": "d2-p1", "start": 1048576, "size": 512108789760, "kind": "linux"}]}]}
  ```

  The ids of new partitions are told apart over all disks. Refused: a disk named twice, `more_disks` with `"mode": "erase"`, a boot
  partition on another disk than the EFI partition, and a used partition that is on none of the disks named. Windows' partition is shrunk on
  every disk that asks for it before any table is written, and the disk of / comes first.

  On any disk, step 1 also refuses a kept partition that cannot be used as it is (`"format": null`): only btrfs, ext2 to ext4, XFS, F2FS and JFS
  can be /home or /var, and NTFS besides for the other mount points (FAT and exFAT refuse the owners of the files the install puts there).
  Of an old (MBR) partition table it refuses what cannot be done there: a deletion that would remove or renumber other partitions (from 5 on
  their numbers are their order), the EFI partition or /boot for systemd-boot (bootctl takes them on GPT only), the extended partition itself for
  anything, and new partitions that sfdisk would not make: beyond four primary ones (the extended one counts), up to 2^32 sectors or past it,
  over the end of the extended partition, or without 1 MiB before each logical one. Where the extended partition ends only root sees: the page
  has it read (`--probe`) and then offers the room in it and behind it apart; both the page and step 1 give the size that fits
  (`what_an_old_partition_table_does_not_allow`, `new_partitions_beside_and_in_an_extended_one`,
  `free_space_behind_an_extended_partition`). A table of another kind (an old Mac's) can only be used as it is or made new, and a new
  partition cannot begin before the first sector that a GPT table gives out (`a_table_that_cannot_take_the_change_is_found_in_step_1`).
  Encryption applies to every partition that is formatted, but for the EFI partition and /boot. An EFI partition that is kept (Windows' own, for one) gets the OS's boot loader beside what is
  on it, and its firmware fallback file is left alone; when it holds Windows' boot manager, the boot menu gets an entry for
  Windows ("Windows in the boot menu", below).
  A kept partition with a FAT file system is checked before it is mounted (`fsck.fat -a`), as each start of the new system does it
  by its line in fstab. A power cut can leave two files there that have the same clusters, and the check cuts one of them short: it
  must not find that later in a file that the install has written. A sound file system is not changed
  (`a_kept_fat_partition_is_checked_before_it_is_mounted`). On one kind of damage that check does not come to its end for hours, and
  it must not be ended, since it may be writing. So step 1, which changes nothing, makes the same check without writing
  (`timeout 60 fsck.fat -n`), and where that takes longer than a minute the install stops there and says what to do
  (`a_kept_fat_partition_whose_check_does_not_end_stops_before_the_disk_changes`).

  On systemd-boot a plan may also have a boot partition: mount point `/boot`, format vfat, `kind` xbootldr for a new one, and
  that kind for nothing else ("a new partition for /boot has to be of kind xbootldr, and one of that kind is only for /boot";
  on GRUB the kind is refused, as before), since systemd-boot finds the boot partition by its type. An existing partition used
  for it gets the XBOOTLDR type, `BC13C2FF-59E6-4262-A352-B275FD6F7172`, and the install stops when sfdisk cannot set it. It is always formatted
  ("the boot partition (/boot) must be formatted (it only contains the startup files, which are created new)"), at least 1 GiB ("needs at least 1 GB"), and needed
  beside an EFI partition kept as it is ("if you keep the EFI partition as it is, you also need a boot partition (/boot) for
  the startup files"). `/boot/efi` still names the EFI partition in the plan; it is mounted at `/efi` beside a boot partition, and
  at `/boot` without one, when it then needs at least 1 GiB itself. On GRUB the plan's check refuses a `/boot` ("/boot
  can't have its own partition, because this system starts from /boot inside /").
  The window offers `/boot (boot partition)` among the mount points only on systemd-boot. Tests:
  `a_boot_partition_only_with_systemd_boot_and_always_made_new` (plan.rs), `with_systemd_boot_the_boot_partition_needs_a_gigabyte`
  (install.rs), `a_boot_partition_or_an_efi_partition_holding_boot_needs_a_gigabyte` (esp.rs), `with_systemd_boot_a_boot_partition`
  (the window's partitions.rs).
- What it refuses before it changes anything (exit code 2, one `ERROR` line): anything that is not a JSON object, a value of the
  wrong kind (it gets that value's message), a name, language or keyboard with a line break at the end, a password with a line
  break in it (chpasswd reads one account per line; the disk's password ends at Enter where it is typed at start-up), a time zone that is not a name under
  /usr/share/zoneinfo, and text that is not Unicode (a lone surrogate) or a plan nested deeper than 20 levels ("the plan is not
  JSON").
- A two-part plan: the window sends a first line at the Disk page's confirmation, the plan so far (no `user`, `hostname`,
  browsers or extras) with `"stage": "disk"`, checked without the account. Steps 1 to 7 run on it (partitions, encryption with
  both key slots, formatting, the copy, the system's language, keyboard, font and time zone, the start-up images, and GRUB
  on the EFI partition (systemd-boot on one made or formatted now; one kept as it is gets it in step 9), but not its firmware
  boot entry: that is written in step 9, so an install stopped before the Install click leaves the firmware's boot entries as
  they were); then the
  program says `READY` and reads the second line, the whole plan, checked in full, every value of the first line unchanged
  (otherwise it stops: "your choices for the disk changed after it was prepared"). Standard input ending first (the window closed)
  ends the copy at once and else stops it before its next step, from step 2 to 7 ("stopped before step 5 (copying the system) because the installer was closed
  before it got the rest of your choices"), or at `READY` ("stopped before the installer got the rest of your choices"), with everything
  unmounted and every encrypted partition closed, as for any other stop; the steps already done stay done (tests:
  `a_window_closed_during_the_disk_part_stops_the_install_before_its_next_step`,
  `the_first_part_alone_stops_after_the_copy_and_unmounts`). Without `"stage"`, the plan is the whole of standard input, as before, and the same ten steps run
  in one go.
- It reports one line each, and the window shows them: `STEP n N ms text` (step n of N started, ms milliseconds after the
  program did; the window also reads `STEP n N text` from a program that does not time its steps), `PROGRESS n P text`
  (P percent of step n is done, and what it is doing: "Step 8's progress" below), `INFO text`, `WARN text`
  (shown as a note, the install goes on), `SAID program: line` (for the log only: "A failed download in step 8" below),
  `ERROR text` (it stopped), `READY` (a two-part plan's first part is done),
  `TIMING {...}` (the timing record below; not shown), `DONE ms` (the milliseconds since it started). The window keeps every
  line, and what the program writes on standard error, as the install's log (above).
- `COMMAND --check` (with the plan on stdin) checks the plan without changing anything.
- Browsers: the installer integration may name a list, `browsers = /usr/share/OS/installer-browsers.json`, holding
  `{"browsers": [{"id", "name", "note", "chosen"}, ...]}` (anything else in an entry, how to install it, is the OS's business; its `packages`, when it names them, tell the window
  whether the medium has the browser: all of them in the live system's /var/lib/pacman/local).
  With a list, the plan also carries `"browsers": [ids chosen]` and `"default_browser": id`; without one there is no Browsers page
  and the plan says nothing about browsers.
- Optional parts (Labyrinth: "Optional software", with the groups "AI and security" (Sarina, Heimdall), "Devices" (Logitech,
  gaming mice, Razer, Corsair, Xbox controllers, HP printers, firmware updates) and "This laptop"): the integration may name `extras = /usr/share/OS/installer-extras.json`,
  holding `{"title", "intro", "extras": [{"id", "name", "note", "group", "chosen" | "chosen_if_exists": "/absolute/path" |
  "chosen_if_usb": ["1532", ...] (+ "usb_kind") | "chosen_if_machine": {...} | "chosen_if_cmdline": "word" |
  "chosen_if_language": ["ja", ...], "needs": ["secure-boot", "encryption"]}, ...]}`. One page, titled by
  the file, shows each with a switch, under its group's heading (entries of a group listed together, in the file's order); an entry
  starts switched on when `chosen` is true, its `chosen_if_exists` file is on the live system (the medium carries it), its
  `chosen_if_cmdline` word is on the live system's kernel command line (`/proc/cmdline`, whole words: Labyrinth's screen reader
  after the medium's boot entry with speech, `accessibility=on`), the language on the Welcome page or the keyboard is one of its
  `chosen_if_language` (language codes; Labyrinth's font for Japanese, Chinese and Korean; it follows both until they are set, and a
  switch pressed by hand afterwards stays), or this computer asks for it: a USB
  device plugged in from one of its `chosen_if_usb` vendors (hex ids from /sys/bus/usb/devices/*/idVendor, compared without case) or
  exactly one of its `vendor:product` ids, or the computer is what `chosen_if_machine` says (one rule, or a list of rules of which
  any one will do; a rule's keys all hold: `cpu_vendor`, `battery`, `tablet_switch`, `absent` (a path that must not exist) and
  `present` (a path that must exist, such as a Thunderbolt controller's /sys/bus/thunderbolt/devices/domain0)). `usb_kind` narrows a vendor id to one kind
  of device, read from the device's USB interfaces: `keyboard`, `mouse`, `input` (either: the HID boot interfaces every keyboard,
  mouse and wireless receiver has), `printer` (USB printer class) or `gamepad` (an Xbox controller's own interface); a Corsair fan
  controller is then no Corsair keyboard. That matching is packages/device-offers' library, which the installed system uses again to
  offer the same software later (once online, or when such a device is plugged in). An entry whose `chosen_if_machine` rules all
  ask for a `battery` or a `tablet_switch` is for laptops, and is not shown on a computer with neither. An entry that `needs`
  something of the new system (`"needs": ["secure-boot", "encryption"]`: Labyrinth's fingerprint reader, which opens nothing without both) is
  shown only while the choices give it that: the disk is encrypted, and Secure Boot will be set up (the OS asks for it, the firmware
  is in setup mode and the rest of "Secure Boot" in this document holds). Its switch keeps its place meanwhile: encryption turned off
  takes the entry out of the page, the summary and the plan, and turned on again brings it back as it was. The install program asks
  once more, of the system it makes (it also sees another system's boot loader on the EFI partition), and leaves such a part out;
  the last page says so. A word it does not know, or anything but a list of words, leaves the entry out. Offline, one line
  above the parts (and above the browsers) says that they need the internet to be installed now and that Agora has them later; when the medium
  carries some of them, the others are marked "Needs internet" and the line is about those. The plan carries `"extras": [ids chosen]`; with
  no file there is no page and no key. (Labyrinth installs what the medium does not carry at the first login, online.) A part
  left off takes its component's packages from the new system, except those a chosen part needs and those in `base_packages`.

Modes: `erase` (the whole disk) and `manual` (partitions chosen by hand, Calamares-style; the window's Install alongside Windows
is a manual plan too). A manual plan may shrink Windows' NTFS partition first, `"shrink": {"part": "/dev/nvme0n1p3", "size":
644245094400}` (bytes; its end on a MiB boundary; not with `"new_table": true`), the new partitions then going into the room
made ("Windows' partition shrunk", below). A manual plan may use several disks (`more_disks`, above); `erase` is one disk.

## How the program installs

`yggdrasil-install-system` checks the computer (UEFI, every disk of the plan there and not in use, the one of / at least `min_size_gb`) and, at the end of that first
step, says Secure Boot's state in plain words (`INFO Secure Boot is on`, `is off`, `is in setup mode (no keys are enrolled,
so nothing is checked at startup)`, `this computer doesn't support Secure Boot`, or that it could not be read), from the
firmware's variables `SecureBoot-8be4df61-93ca-11d2-aa0d-00e098032b8c` and `SetupMode-8be4df61-...` under
`/sys/firmware/efi/efivars` (`yggdrasil_conf::secure_boot`, packages/yggdrasil-conf/src/secure_boot.rs, which the fingerprint reader and the graphics card unlock read too; setup mode first, since nothing is checked then). The line is in the window's
log and the new system's `/var/log/installer.log`, where a start-up problem is looked into; for an OS that does not ask for Secure Boot's
set-up (`secure_boot`, below) the install does the same either
way (`step_one_says_secure_boots_state_and_installs_the_same_either_way`; each state from made-up variables, in yggdrasil-conf:
`secure_boot_on_off_and_setup_mode_from_the_firmwares_variables`). Then it writes a GPT with a 1 GiB EFI
partition (2 GiB on systemd-boot) and the rest for the system (then `udevadm settle`, and each partition it is about to use looked for every 50 ms,
up to 10 s, until its device is the kernel's; no fixed wait), optionally LUKS2 (the partition's old contents discarded first with `blkdiscard`, where the drive supports it, since
neither luksFormat nor mkfs's TRIM inside the encryption clears them; two key slots, made before the copy, as the next
paragraph says; the key file waits in a root-only folder in `/run` until the new system has it, on systemd-boot until its slot
is removed at the end of step 9; those of other encrypted partitions until then, with GRUB until the install ends), btrfs with `@`, `@home`, `@cache`, `@log`, copies the system from the
medium (`unsquashfs`), sets it up inside (the OS's `cleanup` program, language (built with `localedef` only when the image's
`localedef --list-archive` lacks it, and then only that one; `/etc/locale.gen` still lists it), keyboard, time zone, name, the account in `wheel`
with sudo; root stays locked; greetd as the login screen), builds the start-up images (`sd-encrypt` or `encrypt`, whichever the
system's mkinitcpio uses; `sd-encrypt` on systemd-boot; every kernel's at the same time, one `mkinitcpio -p` for each preset in `/etc/mkinitcpio.d`, each exit
code checked, `mkinitcpio -P` where there is no preset; first every kernel's copy is made anew as its package has it, in
`/boot`, or on systemd-boot where its preset reads it), installs GRUB and the firmware's fallback copy of it while the images build (its settings written first, since grub-install
reads `GRUB_ENABLE_CRYPTODISK`; its two calls one after the other, as they share `/boot/grub/x86_64-efi`; GRUB's own with
`--no-nvram`, since in a two-part plan this comes before the Install click), writes the boot menu once both are done
(`grub-mkconfig`, then the OS's `boot_menu_theme` if it names one), then GRUB's firmware boot entry as grub-install 2.16 would
have written it (`efibootmgr -q -c -d DISK -p N -w -L ID -l \EFI\ID\grubx64.efi`: the OS's name with `_` for spaces as the
label and folder, N the EFI partition's number; none when an entry the firmware lists already names that file on this
EFI partition, by its PARTUUID; an earlier install's on another disk does not count),
and runs its `finish` program. Labyrinth's integration file names `labyrinth-install-cleanup` and `labyrinth-install-bootfinish` for those,
and no `boot_menu_theme`: its finishing program installs the menu's look itself, after its own GRUB settings and with other
systems found (os-prober), so the menu is written twice (the plain one here, then the themed one) and os-prober runs once.

**On systemd-boot** (YGG-443). An OS whose integration file says `boot_loader = systemd-boot` starts through systemd-boot and
unified kernel images (UKIs: the kernel, its start-up image and its command line in one EFI program, which mkinitcpio
builds from the OS's own presets, or the OS's own hook after mkinitcpio's image). `/boot` is where they live: the EFI
partition itself (Erase makes it 2 GiB, since it holds every image), or a boot partition (XBOOTLDR, FAT) with the EFI
partition at `/efi` (beside Windows, or chosen by hand). Both are mounted with `umask=0077`. What differs from the steps
above:

- Step 1, for an encrypted disk: the medium's `/etc/mkinitcpio.conf` must name the `systemd` hook, since `sd-encrypt` opens the
  disk; otherwise the plan is refused before anything changes ("encryption with systemd-boot needs startup images built with systemd,
  but this installer's /etc/mkinitcpio.conf doesn't have the systemd hook. Install without encrypting the disk"), also by
  `--preflight`. bash reads the file as mkinitcpio does (it sources it), so a comment that names systemd, or a `HOOKS=` line
  that a later one replaces, does not count, and an array over several lines or one grown with `HOOKS+=` does. Its drop-ins
  are not read: the live medium's own build its image with busybox, and the OS's `cleanup` removes them; step 7 reads the new
  system's.
- Step 3, for an encrypted disk: the password's key slot is Argon2id calibrated to 2 s with cryptsetup's own threads and
  memory (`--pbkdf argon2id --iter-time 2000`), since GRUB never reads it ("The encrypted disk's key slots", below).
- Step 6, fstab: what is encrypted goes by the name it is opened under, `/dev/mapper/<id>-root` for /, on every boot loader.
  By its UUID a file system on any other disk, a stick's for one, could be mounted at `/home` in its place.
- Step 6, right after fstab: `/etc/kernel/cmdline`, one line (0644): the OS's `kernel_options`, `root=UUID=<uuid>` (on an
  encrypted disk `root=/dev/mapper/<id>-root`, the name the disk is opened under, and no `rd.luks` words),
  `rootflags=subvol=@` on btrfs, and `rw`. It is there before anything can build an image (the OS's `cleanup` may), so no
  image ever carries the live medium's line, and a `kernel_options` word of the live medium's (`archiso...`, `copytoram`,
  `copytoram=...`) stops the install. Only the installer writes this file (the contract in CONTRACTS.md, "systemd-boot
  installs").
- Step 6, after the OS's `cleanup`, for an encrypted disk: `/etc/crypttab` (0600) is written anew, a comment line and the
  disk's line `<id>-root UUID=<LUKS UUID> none x-initrd.attach` (whatever the image's file held goes), then one for each other encrypted
  partition ("The other encrypted partitions", below). `sd-encrypt` copies
  the lines marked `x-initrd.attach` into every start-up image, where systemd asks for the password (with `sd-vconsole`
  among the hooks, as in mkinitcpio's own `mkinitcpio.conf`, in the keyboard layout chosen: the new system's
  `vconsole.conf`). No key file for / goes into the new system, and the drop-in `/etc/mkinitcpio.conf.d/<id>-encrypt.conf` places
  `sd-encrypt` before `resume` and `filesystems` without a `FILES` line.
- Step 7, before any image: every `/etc/mkinitcpio.d/*.preset` sets `default_uki` to `/boot/EFI/Linux/<id>-<kernel>.efi`
  (`<id>` is os-release's `ID`), where loader.conf's default finds it, or sets none but a `default_image`, from which the OS's
  own hook makes the UKI there (YGG-457; the contract in CONTRACTS.md); and the folder of its `default_image` is there
  (mkinitcpio refuses an image whose folder is missing). Otherwise the install stops before any image is built ("the
  system's startup presets don't create a unified kernel image: ..."). The installer never writes presets: the OS's `cleanup` does.
  Each kernel's copy goes where its preset reads it (`default_kver`, else `ALL_kver`), so an OS can keep it on `/`, which is
  encrypted with the disk, and not in `/boot`.
- Step 7, before any image, for an encrypted disk, once `<id>-encrypt.conf` is written: every image the presets name
  (`PRESETS`) must have the `systemd` and `sd-encrypt` hooks, as mkinitcpio would read them for it: the preset's own
  configuration file (`<image>_config` or `ALL_config`) alone, or else `/etc/mkinitcpio.conf` and then the drop-ins in
  `/etc/mkinitcpio.conf.d` in mkinitcpio's order. bash reads them inside the new system, where the OS's drop-ins may decide
  by what they find. Otherwise the install stops there, with the install key's slot still on the disk ("the new system's
  startup images wouldn't unlock the encrypted disk, which needs the systemd and sd-encrypt hooks (...): linux.preset
  (default): HOOKS=(base udev ...)"): the OS's `cleanup` or a drop-in of its own (one that sets `HOOKS` after ours, or a
  busybox list) may have changed what step 1 read, and once that slot is gone an image without them could not ask for the
  password. A preset's default image whose settings could not be read counts as one without them.
- Step 7, before the images are built and not beside them: on an EFI partition made or formatted now, `bootctl install
  --esp-path=ESP [--boot-path=/boot] --variables=no --random-seed=no --make-entry-directory=no` inside the new system
  (the firmware's entry waits for step 9). An OS's hook that makes the UKIs may ask the file system of `/boot` whether
  it is sound before it writes there, and gets no true answer while another program writes. On an EFI partition kept as
  it is nothing changes before the Install click, as another system may start from it (step 9), except that a damaged one
  is repaired before it is mounted (`fsck.fat -a`, above). On the one made or formatted now
  `EFI/systemd/systemd-bootx64.efi` must be what bootctl copies, the new system's
  `/usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed` when it has one (bootctl(1), "SIGNED .EFI FILES") and else its
  `systemd-bootx64.efi` (bootctl inside the new system may exit 0 having done nothing, or leave an older one), or the
  install stops; `loader/loader.conf` on the EFI partition (`/boot/loader/loader.conf`, or `/efi/loader/loader.conf`
  beside a boot partition: systemd-boot reads it only there) gets `timeout 2`, `editor no` and `default <id>-*.efi`;
  `systemd-boot-update.service` is enabled, so a newer systemd-boot reaches the EFI partition after systemd is updated
  (a `WARN` when it cannot be). That update first copies the program it replaces to
  `EFI/systemd/systemd-boot-fallbackx64.efi`, on this EFI partition and on one kept as it is (step 9) alike, unless that
  copy already holds the version the computer started with (systemd 262.2's `bootctl update`,
  src/bootctl/bootctl-install.c `copy_one_file`; bootctl(1) does not say it, and `bootctl install` never writes it): a
  file of the system's that no boot entry starts ("Secure Boot", below).
- Step 7, after the images: every preset has its UKI (one whose `PRESETS` leaves out `default` makes none, and mkinitcpio
  exits 0 all the same; so does one that names none on an OS without a hook that makes it), or the install stops ("the
  startup preset linux.preset didn't create a unified kernel image at /boot/EFI/Linux/<id>-linux.efi").
- Step 9, after the Install click, on an EFI partition kept as it is: no bootctl runs, since it would also replace the
  firmware's fallback copy (`EFI/BOOT/BOOTX64.EFI`), which is the other system's. What an earlier install of the same OS left
  there goes first: `EFI/Linux/<id>-*.efi`, and the snapshot entries `loader/entries/snapshot-*.conf` whose `sort-key` starts
  with `<id>-snapshot-`, with the files under `snapshots/` they name (one `INFO` line names them all). The entries that a
  hibernation of that install took out of the menu (`snapshot-*.conf.hibernated`) go in the same way. Another system's files
  stay, its snapshot entries and their files too. A file that one of the remaining entries also names stays, and when an entry
  cannot be read, all the files under `snapshots/` stay. systemd-boot's program is copied to `EFI/systemd/systemd-bootx64.efi` as
  bootctl would copy it (the `.efi.signed` file when there is one; a temporary file, written out to the disk, then renamed),
  `loader/entries.srel` says `type1`, and the check, loader.conf and the update unit follow as in step 7; the EFI partition's
  own loader.conf is kept first as `loader/loader.conf.before-<id>`, with an `INFO` line.
- Step 9, then: the firmware's boot entry starts `\EFI\systemd\systemd-bootx64.efi`, with the same label. None is written when the
  firmware already lists that file on this EFI partition (its PARTUUID, read with blkid): another disk's systemd-boot does
  not count. There is no GRUB menu and no Windows script: systemd-boot lists Windows' boot manager by itself, and with it on
  the EFI partition one `INFO` line says Windows is in the boot menu (hold the space bar while the computer starts).
- Step 9, for an OS with `secure_boot = yes` on a computer that allows it: after the boot entry the keys are made, and the new
  system's systemd-boot is signed and put on the EFI partition ("Secure Boot", below); the OS's `finish` program (step 10)
  signs the unified kernel images and memtest. Until then the program on the EFI partition is unsigned, and nothing checks it:
  the firmware stays in setup mode until the new system's first start.
- The end of step 9, for an encrypted disk, after the boot entry and Secure Boot's signatures and before the OS's `finish`
  program: `cryptsetup luksRemoveKey --batch-mode --key-file <install key> <LUKS partition>` removes the install key's slot,
  and the key is forgotten (`INFO the installer's own key was removed from the encrypted disk. Only the password unlocks it`). The
  password's slot is then the disk's only one. A failure stops the install ("couldn't remove the installer's own key from
  the encrypted disk ..."); an install that stops earlier forgets the key too (its slot stays, and nothing has the key).
- A package's files in /boot from the medium are checked by size and SHA-256 only: FAT keeps no owner, mode or time.
- The window says nothing about the keyboard layout at a boot prompt: that note is GRUB's.

Tests on the made-up computer (`tests/install.rs`, the systemd-boot section): `with_systemd_boot_the_whole_disk_starts_from_a_2_gib_efi_partition`,
`the_command_line_comes_before_any_image`, `presets_that_make_no_uki_stop_before_any_build`,
`a_bootctl_that_put_nothing_there_stops_the_install`, `with_systemd_boot_the_firmware_entry_waits_for_the_install_click`,
`only_an_entry_on_our_efi_partition_is_left_as_it_is`, `with_systemd_boot_beside_windows_a_boot_partition_and_windows_efi_partition_as_it_is`,
`an_earlier_install_s_start_up_files_go_from_a_kept_efi_partition`, `an_existing_partition_formatted_as_boot_gets_xbootldrs_type`,
`an_efi_partition_and_a_boot_partition_both_made_now`, `a_preset_that_builds_no_uki_stops_the_install`,
`the_os_s_own_hook_may_make_the_ukis`, `a_hook_that_made_no_uki_stops_the_install`,
`a_kernel_s_copy_goes_where_its_preset_reads_it`, `a_kernel_s_copy_gets_a_mode_on_the_root_only`,
`an_encrypted_disk_on_systemd_boot_opens_with_the_password_alone` (the exact cryptsetup calls, crypttab when the images are
built, the key there while the boot entry is written and gone before the OS's last checks, no copy of it in the new system),
`a_stopped_encrypted_systemd_boot_install_forgets_the_install_key`, `an_encrypted_disk_on_systemd_boot_needs_images_built_with_systemd`,
`an_encrypted_disk_on_systemd_boot_beside_windows`, `the_medium_s_hooks_are_read_as_mkinitcpio_reads_them`,
`an_encrypted_disk_on_systemd_boot_stops_before_images_that_would_not_open_it` (a drop-in after ours or before it, the new
system's own mkinitcpio.conf, a preset with its own configuration file; an OS's conditional drop-ins pass),
`grub_s_encrypt_drop_in_is_as_before` (GRUB's drop-in, word for word, for both hooks),
`systemd_boot_s_signed_copy_is_what_the_efi_partition_gets_and_is_checked_against` (bootctl's copy and the installer's are
the `.efi.signed` file and pass the check; the unsigned program a bootctl that did nothing left does not) and
`on_systemd_boot_a_packages_boot_files_are_checked_by_size_and_sha256`; Secure Boot on systemd-boot in `tests/secure_boot.rs`;
`an_os_s_settings_make_its_install`, run with an OS's own files (install-system's README), installs it, encrypted, on the boot
loader its integration file names.

Tested in a QEMU/OVMF virtual machine with two Labyrinth OS test images of 2026-12-18, the firmware in setup mode: Erase,
unencrypted (with a TPM and without) and encrypted (one password prompt, the start-up image's, in the keyboard layout chosen;
the password's slot the disk's only one; no key file in any image), each with Secure Boot set up, its keys enrolled at the
first start and Secure Boot on from the second; and beside a made-up Windows (its EFI partition kept at `/efi`, a boot
partition at `/boot`), encrypted and not, with Windows' files unchanged and its boot manager in systemd-boot's menu.

Known limitations on systemd-boot: it has not run on real hardware, beside a real Windows (with BitLocker or without), or with
a firmware that has keys of its own to enroll (OVMF has none: the enrollment's first try, with `--firmware-builtin`, always
failed there, and only the second, without it, enrolled). A real systemd update (sbctl's hook signing the new
`.efi.signed` copy, `systemd-boot-update.service` putting it on the EFI partition at the next start) has not run, only the
update unit with a newer copy signed by hand; nor has a firmware (capsule) update through fwupd: OVMF has no capsule device.
Secure Boot as it is set up now (systemd-boot signed from `/`, the images and memtest by the OS's `finish` program) has not
run in a virtual machine yet: the installs above signed the files where they lay.

**Windows' partition shrunk** (YGG-309). With `shrink` in the plan, step 1 reads Windows' partition again as root before
anything on the disk changes (`INFO checking Windows' partition /dev/nvme0n1p3 before shrinking it (ntfsresize --info)`: the
same reading as `--probe`), and refuses the plan, in step 1, with the reason when Windows left it in use, when it is not
Windows' NTFS partition, is mounted, is used by the plan as well, or would be smaller than Windows keeps ("can't be shrunk
below N MB. Windows uses N MB of it, and 20 GB or 10% of it stays free"). Step 2 then, before anything else on the disk:

1. `ntfsresize --no-action --no-progress-bar --size BYTES PART`, the dry run; if it fails the install stops with ntfsresize's
   words: "can't shrink Windows' partition PART. Nothing on the disk was changed. ntfsresize's dry run said: ...";
2. `ntfsresize --no-progress-bar --size BYTES PART`, its question answered `y` (never `--force`, which would also let it past a
   partition Windows marked to be checked); if it fails, "couldn't shrink Windows' partition PART. The partition table wasn't changed.
   ntfsresize said: ...". ntfsresize moves what lies beyond the new end, shrinks the file system, empties the journal and marks
   the partition to be checked, so Windows runs chkdsk at its next start;
3. `sfdisk --wipe never --wipe-partitions never -N N DISK` with `, SECTORS`: the partition's end moves, its start, type, UUID,
   name and attributes kept (sgdisk is not on the medium);
4. the new partitions, as for any manual plan.

The file system is shrunk before its partition, so a failure in between leaves a smaller file system in a partition as big as
before, which Windows starts from ("Windows' file system on PART was shrunk, but its partition couldn't be (...). Windows still
starts"). The window's question and Done page say that Windows checks its disk. Needs `ntfsprogs` (ntfsresize, ntfscat,
ntfsls), a dependency of the `yggdrasil-installer` package. Tests (`tests/install.rs`, on the made-up computer):
`shrinking_windows_the_file_system_first_then_its_partition_then_the_new_one` (the order, the answer, never `--force`, the
start kept, the volume marked), `a_failing_dry_run_or_shrink_leaves_the_partition_table_untouched`,
`a_volume_windows_left_in_use_is_refused_before_anything_changes` (hibernated, a short `hiberfil.sys`, the fast-start journal,
an unclean one, marked to be checked, mounted: none reaches `ntfsresize --size`), `windows_is_never_shrunk_below_what_it_keeps`,
`the_probe_reads_windows_partition_and_changes_nothing`; random plans with a shrink in `tests/properties.rs` (only the
partition named is resized, a dry run first); the plan's checks in `a_shrink_of_windows_is_checked_before_anything_runs`;
ntfsresize's words and the journal's checks in `src/ntfs.rs`. `tests/ntfs_images.rs` runs the real ntfsprogs on image files in
cargo's own folder, never on a device (each program's paths are checked to be regular files there first): a 128 MiB volume made
with `mkntfs` and 24 MiB of files is read, refused below its files by the dry run with both images unchanged, shrunk to 64 MiB
with its files intact and marked to be checked, and its partition's end moved by sfdisk in a GPT disk image (start, type, UUID,
name and the disk's id kept); and each state Windows leaves (hibernated, a short `hiberfil.sys`, the fast-start journal, an
unclean one, a half-written restart page, a clean one) is written into an image and read as ntfs-3g.probe reads it (its exit
code 0, 14 or 15). CI installs ntfsprogs and ntfs-3g and sets `YGGDRASIL_TEST_NTFS_REQUIRED=1`, so a missing tool fails it.

**Windows in the boot menu.** When the EFI partition the install uses holds Windows' boot manager
(`EFI/Microsoft/Boot/bootmgfw.efi`, the names compared without case, as FAT compares them: an EFI partition kept as it is
beside Windows; one made or formatted for the install holds only GRUB), the program writes `/etc/grub.d/26_windows` into the
new system before the menu is written (step 9; `INFO Windows' boot manager is on the EFI partition /dev/nvme0n1p1, so Windows is
in the boot menu`). That script gives grub-mkconfig a menu entry "Windows" after the system's own, which finds the EFI
partition by its file system UUID (`search --no-floppy --fs-uuid --set=root 7A3B-19C2`, the UUID read with blkid) and
chainloads `/EFI/Microsoft/Boot/bootmgfw.efi`, as os-prober's own entries do: GRUB reads nothing on Windows' partition, so it
needs no NTFS driver, and as the system's own script every later grub-mkconfig (a kernel update, a snapshot) keeps the entry.
Where os-prober is on (`GRUB_DISABLE_OS_PROBER=false` and os-prober installed) the script adds nothing and os-prober's entry
lists Windows instead, so Windows is never in the menu twice. Labyrinth has os-prober in its package lists and its `finish`
program turns it on (`labyrinth-install-bootfinish`), so its menu lists Windows through os-prober, as before this entry
existed; an OS without os-prober (LykanOS) gets this entry. Nothing on the EFI partition changes for it; a script that cannot
be written, or an EFI partition without a usable UUID, is a `WARN` (Windows then still starts from the firmware's boot menu).
Tests on the made-up computer: `beside_windows_the_boot_menu_starts_windows_from_its_efi_partition` (the install beside
Windows, encrypted: the entry names Windows' boot manager on the EFI partition's UUID, is executable and in place when
grub-mkconfig runs; only the new partition is made, no program names Windows' own partitions, and the files on its EFI
partition are as they were; the script, run as grub-mkconfig runs it, gives the entry, or nothing with os-prober on and
installed) and `no_windows_entry_without_windows_boot_manager` (the whole disk erased, an EFI partition with another system's
files only, Windows' EFI partition formatted); in `beside.rs`, `windows_boot_manager_found_without_case` and
`the_menu_entry_starts_windows_boot_manager_by_the_efi_partitions_uuid`. On systemd-boot none of this is written: systemd-boot
lists Windows' boot manager on its EFI partition by itself ("On systemd-boot", above). Known limitation: GRUB's entry has not
been started in a virtual machine with Windows on its disk.

**The encrypted disk's key slots.** GRUB opens the disk at every start to read `/boot`, with the password typed there, and the
start-up image opens it again with a key file, so the password is typed once. Slot 0 is that key file: 4096 random bytes the
start-up image carries, PBKDF2 at its minimum of 1000 rounds (opened at once). No guessing cost helps a key nobody can guess,
and GRUB tries the typed password on slot 0 first, which fails in milliseconds; an Argon2id slot 0 would add its whole cost in
GRUB and again in the start-up image. Slot 1 is the password: Argon2id on one thread with at most 512 MiB of memory, calibrated
by cryptsetup to 2 s (`--pbkdf argon2id --pbkdf-parallel 1 --pbkdf-memory 524288 --iter-time 2000`),. Every
guess at a stolen disk's password then costs half a gibibyte of memory as well as the time, so guessing on graphics cards,
which speeds PBKDF2 up many times over, gains little. GRUB (2.14 and later) runs Argon2 on one thread; measured in a VM on my
PC (GRUB 2.16, KVM), it opened this slot in 3.5 s, a PBKDF2 slot calibrated to 2 s in 3.9 s, and cryptsetup's default
Argon2id (four threads, 1 GiB) in 10.6 s. grub-install needs no `--modules` for it: it builds `luks2` into its image for a
disk it finds encrypted, and `luks2` brings `argon2` (with `gcry_kdf` and `gcry_blake2`), so an OS on GRUB lists GRUB 2.14
or later in its own image (grub-install runs inside the new system; the installer's recipe names grub only as optional, so a
system on systemd-boot gets no GRUB). Memory: at the password prompt GRUB needs the slot's memory free in one piece below 4 GiB; a VM with 1 GiB of
memory opened it in the same 3.5 s, the least I tested. The 512 MiB is a ceiling: cryptsetup lowers it on a computer with
too little memory free while it installs. Systems installed by an earlier installer keep the PBKDF2 password slot they were
made with: nothing changes an installed disk's slots.

On systemd-boot GRUB never reads the disk: the start-up image opens it (`sd-encrypt`, from `/etc/crypttab`) with the password
typed at its prompt. The key file's slot is made the same way, but the key never leaves the root-only folder in memory: it
opens the disk during the install and its slot is removed at the end of step 9, so the password's slot is the only one. That
slot has no GRUB limits: Argon2id calibrated to 2 s with cryptsetup's own threads and memory (`--pbkdf argon2id --iter-time
2000`; up to four threads and 1 GiB). The sequence was run with cryptsetup 2.8.9 on a LUKS2 image file (`luksFormat` with
a 4096-byte random key file and the arguments above, `luksAddKey` of a password with these, `luksRemoveKey --batch-mode
--key-file KEY IMAGE`): `luksDump` then listed one key slot, slot 1, Argon2id with 1048576 KiB and four threads; `cryptsetup
open --test-passphrase` opened it with the password, typed as a line or given whole, and refused the key file and a wrong
password; a second `luksRemoveKey` with the key exited 2.

**The other encrypted partitions** (YGG-785). When the system is encrypted, each partition that the install formats for it is, whichever disk it is
on: `/home`, `/var`, `/srv`, `/opt` and swap. The EFI partition and a boot partition are not, since the firmware or systemd-boot reads them. One that
is kept as it is stays what it was: unencrypted, or encrypted with its own password (below).

- Its old contents are discarded first, as those of / are. It gets a key file of its own (4096 random bytes, slot 0, PBKDF2 at 1000 rounds) and, but for
  swap, the disk's password in slot 1 (Argon2id calibrated to 2 s, cryptsetup's own threads and memory with either boot loader).
- The key file is `/etc/cryptsetup-keys.d/<name>.key` on the encrypted / (0400, the folder 0700). systemd opens the partition with it at each
  start, by its line in `/etc/crypttab`: `<name> UUID=<LUKS UUID> /etc/cryptsetup-keys.d/<name>.key` (swap's with the option
  `headless`). So the password is still typed once. The line has no `x-initrd.attach`: neither it nor the key gets into a start-up image
  (on systemd-boot those lie unencrypted, on the EFI partition or the boot partition).
- A LUKS2 token marks the key file's slot, `{"type":"yggdrasil-keyfile","keyslots":["0"],"salt":"..."}` (`cryptsetup luksDump` lists it). Nothing else tells that
  slot for certain: a recovery key from `systemd-cryptenroll` has 1000 rounds of PBKDF2 as well. The salt is that of the key in the slot. Each new key has
  another, so a slot that `cryptsetup luksChangeKey` gave a key of your own under the old number is not taken for the key file's.
- The names are `<id>-home`, `<id>-var`, `<id>-srv`, `<id>-opt`, `<id>-swap`, and `<id>-swap2` for a second swap partition. `/etc/fstab` has
  `/dev/mapper/<name>`. The LUKS label is the disk label of / with the part before `-crypt` (`Example-home-crypt`; / is `Example-crypt`).
- The password is there for the day / is lost or another system is installed: `cryptsetup open /dev/PARTITION home` on any Linux asks for it. When a key
  file is lost or does not fit, systemd takes the password that was typed for / (systemd-boot: nothing more is asked), or asks for it (GRUB, which asks for the
  first one itself). Swap has no password; when its key is lost, the system starts without it (`headless`: nothing is
  asked for), and it has to be formatted again.
- The header of the encryption takes the first 16 MB of each. Step 1 refuses a partition that is too small for it and its file system
  (`a_partition_too_small_for_its_file_system_is_found_in_step_1`).
- Each has the plain Linux type: a new swap partition too, and an existing one that is formatted gets it (on a disk with a GPT). With the type of a home
  partition systemd would also open it by itself, under a name of its own and with a question for its password.
- Without the disk that `/home`, `/var`, `/srv` or `/opt` is on, the system does not finish starting: after a minute and a half it stops at the emergency page,
  and nothing is written to the empty `/home` on /. With the disk there again, the next start is a normal one. (An unencrypted `/home` on a disk that is missing
  does the same.) When only a swap partition is on the missing disk, the start waits as long and then goes on without that swap.
- Nothing can be resumed from an encrypted swap partition, since the start-up image has no key for it. With GRUB the install therefore adds
  `noresume` to the kernel's options, so that the system does not offer to hibernate. On systemd-boot the OS's `finish` program has to see to that
  (Labyrinth's uses a swap file on /, or writes `noresume`).
- Whoever changes the password has to change it on each of these partitions: / and every line of `/etc/crypttab` whose key is in
  `/etc/cryptsetup-keys.d/`, but for swap and for a partition that was kept, which has its own password.
- Step 1 closes what an earlier try left open under one of these names, also when the new choices do not need it: it would hold its disk. When that is in
  use and in the way, the install stops there with nothing changed. An install that stops later closes all that it had opened.

**Keeping an encrypted partition when installing again.** In "Choose partitions" an encrypted partition can be used as `/home`, `/var` or `/srv` without
formatting it (a plan can name `/opt` too). The page then has a field for its password. Its files and its password stay as they are.

- Step 1 opens it with that password, without writing, and looks what is inside: that is judged like a partition without encryption. Then it closes it again. With a
  wrong password the install stops there, and nothing has changed on any disk; only what was typed counts, not a key that this computer's TPM has for the partition.
  The same goes for one whose content cannot be used and, when the new system is encrypted, for one that has no room for another key (LUKS1 has eight;
  in LUKS2 large tokens can fill the header before its 32 slots are used).
- When `cryptsetup reencrypt` was begun on the partition and has not ended, the install stops before it opens it, in a system without encryption too. Finish that first
  (`cryptsetup reencrypt --resume-only /dev/PARTITION`), and remove no key before: until then part of the partition has the old key and part the new one.
- When the new system is encrypted, step 3 gives the partition a key file of the new system in a free key slot and marks that slot, as above. The start then asks for one
  password, the new system's. When the new system is not encrypted, there is no key file, since anyone with the disk could read it: `/etc/crypttab` has `none`, and
  each start asks for the partition's password. When an earlier system gave this computer's TPM a key for it (`systemd-cryptenroll`), that key opens it without a
  question, for anyone who starts this computer: `systemd-cryptenroll --wipe-slot=tpm2 /dev/PARTITION` takes it out.
- The new system's password does not open the partition. When its key file is lost, the start asks for the partition's own password.
- The partition gets the plain Linux type (on a disk with a GPT), and the new system's label (`Example-home-crypt`) when it has none or one that an installer wrote (it
  ends in `-crypt`). A label of your own stays. LUKS1 has no label.
- At the very end the earlier system's key goes: nobody has it any more once the old / is gone. Only a slot with the installer's mark is removed, and only when
  its token names no other slot, no other token names the slot, the key in it is still the one that was marked, and the typed password does not open it. So the password, a recovery key and a security key stay. A
  partition without a mark (from another system, or with LUKS1, which has no tokens) keeps all its keys, and the install says so.
- An install that stops before that leaves the earlier system its key. What goes wrong while the key is removed is said, and does not stop the finished install.
- Two systems that share the partition: when the key of the one that was not installed anew had the installer's mark, it is gone. Its start then asks for the partition's
  password, unless the one typed for its / opens it too (systemd-boot). It has to find the partition by its UUID, as the systems
  that this installer makes do: the type is another one then, and maybe the label. The page says so.
- Swap and / cannot be kept this way; they are made anew.
- On any `/home` that is kept, encrypted or not, the new account may have a folder from before (`/home/NAME`). It then gets the number that the folder belongs to, so that the
  folder is its own again. When another account or a group has that number, or it is not a person's (1000 to 59999), the folder stays as it is, and the install says how to give it to
  the account: `chown -R NAME: /home/NAME`, as root. A link there stays as it is, and the install says so: the folder that it leads to gets another owner with
  `chown -RH NAME: /home/NAME`. When something else in `/home` has the number too, the install names it: it is the new account's then, and may be another person's.
- Without a folder of its own, the new account gets a number that nothing in `/home` belongs to. Otherwise the first account of the new system would own the folder of the first
  account of the earlier one. The install says that such folders are there, and how to give one to the new account when the same person has chosen another name. Settings >
  Users does the same for an account that was deleted without its folder (`yggdrasil_conf::account_number`). When `/home` cannot be read, no account is made.
- The same goes for a number that an account had before and that nothing in `/home` shows any more: its journal, its crash dumps and its files on other drives would be the new
  account's. `/home/.account-numbers`, which only root can read, has each number that was ever given, and the two ranges that its containers use (`/etc/subuid`,
  `/etc/subgid`). The installer and Settings > Users write it, a rollback leaves it as it is, and so does an install that keeps `/home`. Accounts from before the record are known by
  what they left in `/home`, in the journal and among the crash dumps; which ranges they had nothing says, so the next ones start as many ranges higher. What `/etc/login.defs` says
  about the ranges holds. An account that is made again beside its old folder gets its number and its ranges back (`yggdrasil_conf::account_record`).

Tests: `packages/install-system/tests/kept_encrypted.rs`, one of them with the real cryptsetup and systemd-cryptenroll on a file (skipped without them);
`key_slots.rs` for which slots go; `the_password_of_an_encrypted_partition_is_asked_for` for the page.

Tests: `every_partition_of_an_encrypted_system_is_encrypted` (two disks, two swap partitions, both boot loaders: every call, crypttab, fstab, the keys' modes, the
password nowhere but on standard input), `a_kept_partition_is_not_encrypted_and_a_formatted_one_gets_the_plain_type`,
`an_encrypted_install_that_stops_at_a_later_partition_closes_them_all`, `a_name_that_is_still_open_is_closed_first_or_stops_the_install`,
`a_pacman_that_broke_off_has_the_system_made_again_without_the_updates` (the keys are there the second time), and for random plans
`manual_plans_touch_the_chosen_disk_only`: an encrypted system never gets a file system or swap in the clear.

**The image hook while the OS cleans up.** The OS's `cleanup` program may remove or install packages (Labyrinth removes the
graphics drivers the computer does not need there). Each such pacman run would rebuild every start-up image through
mkinitcpio's pacman hook, and the images are built in the next step anyway. So while `cleanup` runs, the new system's own `/run`
(a fresh tmpfs, gone at the unmount) holds `/run/yggdrasil-install/hooks/90-mkinitcpio-install.hook`, a link to `/dev/null`;
an OS program that finds that folder gives its pacman `--hookdir /etc/pacman.d/hooks --hookdir /run/yggdrasil-install/hooks`
(the second folder's hook of the same name wins, and a link to `/dev/null` masks it). The folder is removed when `cleanup`
ends, so no later pacman skips the hook: the browsers and optional parts of step 8 come after the images, and a change there
to the kernel or what an image holds rebuilds them as usual. `60-mkinitcpio-remove.hook` is never masked. Since that hook
would also have copied an updated kernel to where its preset reads it, the install puts every kernel's copy there right before
the images are built.

**A package's files in /boot from the medium.** mkarchiso empties the system image's /boot (the live medium starts its kernel
from the medium itself), so a package with files there comes into the new system recorded but without them: Labyrinth's
memtest86+-efi, whose GRUB entry ("Memory Tester (memtest86+)") appears only when `/boot/memtest86+/memtest86x64.efi` is
there. mkarchiso also puts memtest86+'s .efi files on the medium, in its own `/boot/memtest86+`, which archiso mounts at
`/run/archiso/bootmnt`. For each package `boot_files_from_medium` names that the new system has, right before the boot menu
is written (step 9), every plain file under /boot in the package's record (its mtree in `/var/lib/pacman/local`, gzip as
pacman keeps it) that the new system lacks is copied from the same path under `/run/archiso/bootmnt` (no link followed),
given the record's owner, mode and time, and checked as `pacman -Qkk` checks it (size, SHA-256, mode, owner, time) before it
takes its name; a folder it needs is made with the record's owner and mode. On systemd-boot /boot is FAT, which keeps no
owner, mode or time: a file is checked by its size and SHA-256 only, and setting the rest may fail without a word. An `INFO`
line names the files copied (and what they were checked by). A file
that is not the record's keeps none of the package's files (those already copied and the folders made for them are removed
again), and a file the medium lacks is left out: both are `WARN` lines, so the window keeps them as notes, and they say how
the files come later (the package's next update, or `sudo pacman -S NAME` now). Started with archiso's `copytoram` (the image
copied into memory at boot, which unmounts the medium), nothing can be copied, and the note says so. The install never stops
for it. Tested on the made-up computer (the files copied and checked before the menu is written, a file the medium lacks, a
start from memory, a file that is not the record's, a record that cannot be read), and with memtest86+-efi 9.00's own record
and files in a user namespace: afterwards `pacman --root NEW -Qkk memtest86+-efi` found both .efi files as the package has
them.

**Secure Boot.** An OS that says `secure_boot = yes` has it set up by the install, on the computers that allow it, on GRUB and
on systemd-boot; for any other OS nothing here runs and the log says nothing of it. The decision is made once, at the start of
step 7, before the boot loader is installed (GRUB's options depend on it, and on systemd-boot an `EFI/systemd` found then is
another system's), and said in one line: `INFO Secure Boot will be set up with ...`, or `INFO Secure Boot isn't set up: REASON`. It is
set up only when all of this holds:

- the firmware is in setup mode (no platform key enrolled: a firmware's "clear the Secure Boot keys" or "reset to setup mode"). The install
  never changes the firmware's keys itself during the install, and a computer with its factory keys enrolled is left as it is, with the reason;
- on GRUB, the computer has a TPM 2.0 (`/sys/class/tpm/tpm0/tpm_version_major` is 2): GRUB 2.16 needs one under Secure Boot (below).
  systemd-boot needs none: the firmware checks each unified kernel image's file, with the kernel, start-up image and command line inside it.
  What the image's stub takes from outside that file is not checked: the OS's presets name the stub (Labyrinth's takes no start-up image, credentials or add-ons);
- the new system has `sbctl` and no sbctl keys (`/var/lib/sbctl/keys`, or the older `/usr/share/secureboot/keys`; keys that came with the image
  are never reused, and a `WARN` says so). The folder `/var/lib/sbctl` alone is no sign of keys: sbctl's package hook makes it, with empty
  lists, in every image that has sbctl;
- no other system's boot loader is on the EFI partition (a folder under `EFI/` other than `BOOT`, `Microsoft` and the OS's own, compared
  without case): it is not signed with these keys and may stop starting unless Microsoft signed it (a distribution's shim still starts, since
  Microsoft's keys stay). Other disks cannot be checked. On systemd-boot an `EFI/systemd` or `EFI/Linux` already there counts (another
  system's systemd-boot and images, or an earlier install's), and so does the OS's own folder: it is GRUB's, which systemd-boot never
  writes, so there it is an earlier install's GRUB, whose system may still be there. Such an EFI partition is shared, without Secure Boot;
- on systemd-boot, an encrypted / is btrfs. A signed start-up image must not open another disk that somebody has given the same UUID, and
  what tells them apart is a secret in a place that btrfs leaves free (Labyrinth's keeper puts it there and into its images).

A firmware that has no Secure Boot, or whose state cannot be read, says so as its reason. One that is on or off but not in setup mode is
told how to have it set up (clear its Secure Boot keys before installing).

*GRUB.* Both `grub-install` calls (GRUB's own copy and the firmware's fallback copy) then end with `--disable-shim-lock --modules=tpm`;
without the decision they are exactly as in the steps above. Under Secure Boot (setup mode off, Secure Boot on) GRUB 2.16 locks itself
down and refuses every file it loads ("verification requested but nobody cares") unless a verifier takes it. There is no shim here, and
the `tpm` module is the one verifier that needs no signature file for each file: with a TPM present it takes and measures every file, every
GRUB command and the kernel command line. `--disable-shim-lock` stops GRUB asking a shim that is not there. The kernel itself is then
checked by the firmware, against the enrolled keys (GRUB hands a modern kernel to the firmware's `LoadImage`). The initramfs, `grub.cfg`
and the command line are not verified, and a kernel that is not a PE image (or an old stub) is started by GRUB's legacy loader without a
check. On an encrypted install the disk's encryption keeps those files from being changed without the password; on an unencrypted one
nothing does, and anyone with the disk can change them. A TPM switched off in the firmware afterwards stops the computer from starting under Secure
Boot until it is switched on or Secure Boot is off. `GRUB_OPTIONS` in src/secure_boot.rs is the one place the two options are written.

*systemd-boot.* Nothing of the boot loader's install changes: bootctl (or the installer's copy on a kept EFI partition) puts the
program there as in the steps above, unsigned until the end of step 9; nothing checks it before the keys are enrolled at the first
start. Nothing that lies on `/boot` or on the EFI partition is ever read to be signed. Both can be written without the disk's
password, so a file there may be anybody's. One file is signed by the installer, from `/` to `/`:

- the new system's own program, `sbctl sign -s -o /usr/lib/systemd/boot/efi/systemd-bootx64.efi.signed
  /usr/lib/systemd/boot/efi/systemd-bootx64.efi` (`sign_systemd_boot` in src/secure_boot.rs), kept in sbctl's list of signed
  files. This signed copy then goes on the EFI partition (`signed_program` in src/systemd_boot.rs; each file written beside its
  place, flushed, then renamed): over the program (`EFI/systemd/systemd-bootx64.efi`), and over the firmware's fallback copy
  (`EFI/BOOT/BOOTX64.EFI`) on an EFI partition made or formatted now. bootctl install and update copy the `.efi.signed` file
  whenever it is there (bootctl(1), "SIGNED .EFI FILES"), so after systemd is updated sbctl's package hook signs the new
  program to it (`sbctl sign-all`) and `systemd-boot-update.service` puts that copy on the EFI partition at the next start.

The OS signs what it builds, once the keys are there: its `finish` program builds the unified kernel images again
(`/boot/EFI/Linux`), and signs them, its snapshot entries' images (`/boot/snapshots`) and `/boot/memtest86+/memtest86x64.efi`
(CONTRACTS.md, "systemd-boot installs"). An OS whose program does not is not set up: everything is looked at after it (below).

A `/boot/vmlinuz-*` is never signed: a signed kernel would start with any start-up image and command line, while a unified
kernel image holds all three under one signature.

bootctl's backup of the program it replaced, `EFI/systemd/systemd-boot-fallbackx64.efi` (step 7), is neither signed by the
install nor in sbctl's list, and need not be. It is a copy of the program that was on the EFI partition, so it carries the
signature that program had; it is not there at the install (the first systemd-boot update writes it); and nothing starts it:
the firmware's boot entry names `EFI/systemd/systemd-bootx64.efi`, bootctl adds its own entry for the backup ("Fallback" and
the label) only when it may write the firmware's variables, which it may not at the install or in
`systemd-boot-update.service` (`--variables=no`), and systemd-boot's menu lists nothing of `EFI/systemd`. A plain `sbctl
verify` lists it as not signed when its signature is an older key's.

A change of keys by hand (new ones made, sbctl's list signed again) reaches only the `.efi.signed` copy in the system: the program
on the EFI partition and the fallback copy keep the old signature, since `systemd-boot-update.service` copies nothing while the
version is the same. So before the old key leaves db, `bootctl install --variables=no` puts the newly signed copy in both places
(on an EFI partition kept beside another system, copy the `.efi.signed` file over `EFI/systemd/systemd-bootx64.efi` instead, since
bootctl would replace that system's fallback copy too), and the OS signs its images and memtest anew. Otherwise the computer starts
only with Secure Boot off.

*Keys and signatures,* at the end of step 9 after the Install click and the firmware's boot entry, and before the OS's
`finish` program, which signs with them: `sbctl create-keys`, then on GRUB one `sbctl sign -s FILE` for GRUB's own file in its
folder on the EFI partition (`EFI/<name>/grubx64.efi`), the fallback copy `EFI/BOOT/BOOTX64.EFI` when it is there (it is not
written on an EFI partition kept as it was, and its writing may fail without stopping the install), every `/boot/vmlinuz-*`
and `/boot/memtest86+/memtest86x64.efi` when it is there (never a file of Windows' or of another system), and on systemd-boot
the one signature above and its copies.

*Is everything signed?* In step 10, after the `finish` program, which builds the start-up images again: `ESP_PATH=ESP sbctl
--disable-landlock verify --json` (ESP is where the EFI partition is mounted: `/boot/efi` on GRUB, `/boot` or `/efi` on
systemd-boot) of the same files on GRUB, and on systemd-boot of everything a start may start (`systemd_boot_files` in
src/secure_boot.rs): the program on the EFI partition; the fallback copy when it is a systemd-boot, by the words bootctl knows
one by (`#### LoaderInfo: systemd-boot`), so Windows' own is not asked about; the `.efi.signed` copy; every `.efi` file under
`/boot/EFI/Linux` and `/boot/snapshots`, at any depth; and memtest when it is there. When the program is not there, or no
image is in `/boot/EFI/Linux`, the install stops with an error, as in step 7: that system would not start, whatever Secure
Boot is. The look tells whether a file is signed, not how. `--disable-landlock` turns sbctl's sandbox off for this check,
which only reads: with it on, sbctl 0.18's verify reads only the EFI partition and the files in its own list and leaves every
other file it is given out of its JSON, so the unified kernel images on a boot partition beside an EFI partition at `/efi`
would never be found signed. Only the JSON counts: sbctl exits 0 for an unsigned file and prints nothing for a file that is
not a program (nor for any other file then), so every wanted file must be reported with `is_signed` 1, and empty or unreadable
JSON is a failure; an empty answer is said as "one of these isn't an EFI program", with the files.

Every failure of the two is
one `WARN Secure Boot isn't set up: WHY. The system starts as before, with Secure Boot left off in the firmware` (WHY ends
with what sbctl said when one of its runs failed; the not-signed form names the files), and the install goes on to `DONE`:
Secure Boot stays off in the firmware and nothing is checked, as before. The signing keys are plain files in
`/var/lib/sbctl/keys`, protected by the disk's encryption (an install onto an unencrypted disk is set up the same way, and the
keys are readable by anyone holding the disk).

*The certificate for every account.* Once the signatures are made, the install copies the public certificate they are
made with (sbctl's `/var/lib/sbctl/keys/db/db.pem`, for root only) to `/var/lib/yggdrasil-install/secure-boot.pem` (0644,
its folder 0755), before the OS's `finish` program, so the "fresh install" snapshot holds it too, and takes it away again
when a file is found not signed after that program. With it a program without
root can tell whether Secure Boot can be switched on for this system (`yggdrasil_conf::secure_boot::keys_enrolled`): the
file is there, so the boot files were signed, and the firmware's `db` holds that very certificate and is not in setup mode,
so the enrollment below worked and nobody has changed the firmware's keys since. Where the firmware cannot be asked, the
answer is "not known", never "enrolled". sbctl's key folder tells neither: it is
there after a failed signature or enrollment too. Not seen this way: a boot file changed or built unsigned after the
install, and on GRUB a TPM switched off later. Settings' fingerprint page is what asks (docs/LAPTOP.md, "Fingerprint
reader"). A copy that fails is one `WARN couldn't save the certificate the boot files are signed with for Settings:
WHY`, and Secure Boot is set up all the same. An install from before this file has none, and Settings does not ask for
Secure Boot there.

*Enrolling the keys* is the new system's first start, not the install's. Once the signatures check out and the OS's `finish` program has
succeeded, the install writes a root-only marker (`/var/lib/yggdrasil-install/secure-boot-pending`, 0600: empty on GRUB; on systemd-boot
the lines `loader=systemd-boot` and `esp=/boot` or `esp=/efi`) and enables
`yggdrasil-secure-boot-enroll.service` (shipped in the `yggdrasil-installer` package, which stays on the installed system): an install that stops at
its last checks arms nothing, and the "fresh install" snapshot holds neither the marker nor the unit's link. When the new system has reached
`graphical.target`, so the signed boot loader and kernel have started on this computer, the unit runs `yggdrasil-install-system --secure-boot-enroll`:
it reads the marker, takes it away and writes the removal out to the disk (one try only; when either cannot be done, or the marker says
anything else, nothing else runs; an empty marker on a system with `/etc/kernel/cmdline`, one on systemd-boot, is not the install's
either), checks again
that the firmware is still in setup mode and, on GRUB, has its TPM, and that everything is signed, by the same `sbctl
--disable-landlock verify --json`, told the EFI partition the marker names: on GRUB every file in sbctl's own list of signed
files (`/var/lib/sbctl/files.json`: the `output_file` of each entry, the file `sbctl verify` checks), and a list that is
missing or empty stops it; on systemd-boot everything a start may start, as at the end of the install, and beside it what that
list has (fwupd's program, say), which may be empty or not there. A list that is not as sbctl writes it stops it on both, and
so does an EFI partition without systemd-boot or a `/boot/EFI/Linux` without an image (the system started from them, so none
there means that they cannot be read: a boot partition not mounted, say). Then it runs `sbctl enroll-keys --microsoft
--ignore-immutable --firmware-builtin=db,KEK` and, when enrolling with the firmware's own keys fails (for whatever cause),
says so and runs it once more without the last option. `--microsoft` keeps Microsoft's keys (Windows' boot manager and
graphics cards' firmware are signed by them); with it, as with `-t`, `-a` or `--yolo`, sbctl skips its check of the firmware's
event log for option ROMs, since Microsoft's Option ROM CA is then in db. `--ignore-immutable` skips only sbctl's check of
efivarfs' immutable flag on the keys (sbctl clears the flag where it writes). It never uses `--yolo` or
`--yes-this-might-brick-my-machine`, `-t`/`--tpm-eventlog` or `-a`/`--append`. The journal says either `INFO Secure Boot keys
enrolled ...` or `WARN Secure Boot keys not enrolled: WHY` (exit code 1; the system keeps starting as before). Secure Boot's
checks begin at the next start, when the firmware's Secure Boot option is on; `sbctl status` shows the real state after that
start.

What a person should know: the install medium (its boot loader is not signed with these keys) starts only with Secure Boot off; reinstalling
over a computer whose keys these are means clearing the firmware's Secure Boot keys first, since the medium only starts with Secure Boot off, and the install then finds the old keys still
enrolled (the firmware not in setup mode, Secure Boot off) and sets nothing up; other systems on other disks that Microsoft did not sign stop starting; clearing the
firmware's keys can also empty its revocation list (dbx) on some computers, which this does not manage. Tests: `tests/secure_boot.rs` (the decision and each reason, the
files, the order against the Install click and the finish program, every failure, the certificate left for every account and before the
snapshot, the first start's enrollment; on systemd-boot the one signature and its copies, with no TPM, beside Windows (whose
fallback copy is neither replaced nor asked about), an EFI partition kept with a systemd-boot or the OS's GRUB of before, the
Install click, every file left unsigned after the finish program, and the enrollment's check of everything a start may start
whatever sbctl's list has, of an empty image folder and of its marker) and the module's own (`decide` with and without a TPM
on each boot loader, `systemd_boot_files` on either layout, with and without a fallback copy of ours and memtest, never a
kernel; the marker's round trip; `efi_programs`). What these rely on of sbctl 0.18 I checked with throwaway keys and a
configuration file of their own (`sbctl --config`), on copies of systemd-boot's program, never with the computer's keys: `sign
-s -o OUT IN` lists IN with OUT as its `output_file`, `sign` without `-s` lists nothing, `verify --json` names each file asked
about with `is_signed` 1 or 0 (the unsigned input 0), a file signed again is left as it is, and so is a signed `-o` output
while its input is unchanged (`sign-all` signed it anew once the input had changed), and two signings of the same program a
second or more apart differ, in the signature only (about 500 bytes after the program's own end), each carrying its own
signing time: both verify.

**Timing.** The program's clock starts when it does. Each `STEP` line carries the milliseconds since then and `DONE` the
total. Right before the new system is unmounted, the program writes `/var/log/yggdrasil-install-timing.json` into it (0644)
and prints the same record as a `TIMING` line:

```json
{"steps": [{"step": 1, "name": "Checking your computer", "ms": 120}, ...],
 "parts": [{"name": "start-up images (mkinitcpio)", "ms": 7410}, ...],
 "waiting_ms": 0, "install_to_done_ms": 61200, "total_ms": 61200}
```

Step names and milliseconds only: no disk, size, account, computer name or anything else of the person or the computer. The
parts are timed inside their steps: the OS's clean-up, the language, the start-up images, the account, the browsers, the
optional parts, the boot files from the install medium, the boot loader, the boot menu and its theme, the firmware boot entry, Secure Boot's keys
and signatures and the look at them after the last checks (an OS that asks for it), and the OS's last checks. With a two-part
plan the program starts at the Disk page's confirmation and the person then answers the later pages: it reads the rest of the
plan on a thread of its own as soon as the window sends it, so `waiting_ms` is the time from `READY` until the rest came
(counted in no step) and `install_to_done_ms` runs from the Install click to the record (when Install was clicked before
`READY`, the rest of steps 1 to 7 is in it). With a whole plan the program starts at the Install click and both totals are the
same. The unmount after the record (about a second) is only in `DONE`'s milliseconds.

**Step 8's progress.** Step 8 downloads what the medium lacks (`pacman -S`, the `pacman -Syu` fallback, Flathub), which can
take many minutes. The program follows every program it runs in that step, line by line, and says `PROGRESS 8 P text`: P percent
of the step (four decimals) is done, and what is being done (YGG-280, src/progress.rs). A line comes with each package
(`PROGRESS 8 71.2000 installing firefox (3 of 12)`), and while a program prints nothing, one every four seconds: "downloading
firefox-146.0-1-x86_64 (download 1, 1 package in all), still working (1 min 20 s)". The first one, `PROGRESS 8 0.0000`, comes just
before the step's `STEP` line. The window's bar gives each step an equal tenth and fills step 8's with P; a step without
`PROGRESS` lines counts as half done, as before.

What P is made of: the account is the first 5 % of the step, removing the browsers not chosen goes up to 15 %, the downloads up to 85 %
(the packages together, then each app from Flathub, an equal part each) and the optional parts the rest. With its output in a
pipe pacman (7.1.0) prints no percentages or sizes, only how many packages there are, each download's start (not its end) and
each package and hook as it comes to it; `flatpak install --noninteractive` (1.18.6) prints only each part's start. So of the
downloads begun only those that can no longer be under way count (all but the last eight), and flatpak's parts, whose number is not
said, each take less of the bar than the one before. In a silence the bar goes on, ever more slowly, towards what the next line can
say but never as far: that is not a measure of the download, and the text says since when nothing was heard. P never goes back and
never reaches the end of its part. Packages that have to be removed one at a time share what is left of theirs. Both programs
translate those lines, so the programs read line by line (this step's, and the copy's `unsquashfs` in step 5) run with
`LC_ALL=C.UTF-8`.
Tests: `step_8_moves_at_least_every_ten_seconds` (the made-up computer, with a failed `-S`, the fallback, 25 minutes without a line
and an app from Flathub), `a_failure_in_step_8_keeps_its_words`, the module's own, `a_followed_programs_silences_are_told` (src/sys.rs)
and `the_bar_moves_with_the_program` (the window).

**A failed download in step 8.** A browser that cannot be installed never stops the install: it is one `WARN` line, `couldn't
install firefox: WHY. You can try again from Agora`, or, when the `pacman -Syu` fallback was not to run, `couldn't install
firefox: WHY. It may need the updates, which aren't installed (REASON). Get it from Agora after the first update`. WHY is what pacman or flatpak said (YGG-507, src/failure.rs), never a guess:

| WHY | When |
|---|---|
| there isn't enough free space on the disk | pacman's check of the free space, flatpak's, or the system's "No space left on device" |
| it couldn't be written to the disk | pacman could not write a download or unpack a file, and does not say why (a full disk, when it fetches its lists) |
| the signature check failed | a signature that is wrong, missing, or from a key the keyring lacks or does not trust, on a package, a list or an app |
| some packages conflict with each other | pacman's conflicting dependencies |
| a package's files conflict with existing files or another package's files | pacman's conflicting files |
| couldn't reach the download server NAME (or: couldn't reach the download servers A, B, C, and N more) | every failed download that pacman or flatpak reports is of a server that could not be looked up or connected to, or that never answered |
| the download failed | any other failed download: a server's answer such as 404, one cut off or too slow, a server that went silent once connected; flatpak's timeouts too, as it has the same words for each |
| pacman (or flatpak) stopped with an error (see the installer's log) | anything else |

The servers that were not reached are named, and nothing is said about the internet: pacman does not say on standard error that another
server answered, so its words cannot show that none did. When a server redirects to one that is not reached, pacman names that one,
but flatpak, and pacman when it never answers, name only the first.

When `pacman -S` and the `pacman -Syu` fallback both failed, WHY is the fallback's. When Flathub could not be added, `flatpak install`
only says that the remote is not there, so WHY is what `flatpak remote-add` said. Each of these runs that fails also leaves its own
last lines in the log, a failed `pacman -S` whose fallback then worked too: `SAID pacman -Syu failed (exit code 1)`, then `SAID pacman -Syu:
LINE` for each, eight at most (the last error among them), a line of more than 400 characters without its middle. They are what it
wrote on standard error, and pacman's lines on standard output that name the packages in conflict or the damaged file. A name, password
or query in an address is left out, as every account can read the log. The window shows no `SAID` line; its log has them.
The words are those of pacman 7.1.0 and flatpak 1.18.6, tried on throwaway roots with made-up repositories. Tests: the module's own,
`a_failed_pacman_says_why_and_the_log_has_its_words`, `a_failed_flatpak_says_why_and_the_log_has_its_words` and
`no_internet_never_stops_the_install` (the made-up computer).

**When the window is gone.** Standard output is the window's pipe. When the window is killed during the install, a line the
program writes there fails (EPIPE; Rust ignores SIGPIPE, so the program is not killed by it). That is not an error of the
install (YGG-298): the first failure is noted, and that line and every later one go to the journal instead (`journalctl -t
yggdrasil-install-system`), so the install finishes, or ends the copy, or stops at its next step (the window's standard input closed with it)
and unmounts the new system as for any other stop. The program unmounts after a stop even when the `ERROR` line could not be
said, and a followed program (`unsquashfs`) whose lines can no longer be handled is stopped rather than left writing into the
new system. Tests: `a_closed_standard_output_is_not_fatal` and `a_followed_program_is_not_left_running_when_its_lines_fail`
(src/sys.rs), `a_window_killed_during_the_disk_part_still_leaves_the_disk_unmounted` (the made-up computer, every line failing
from the middle of step 4: the new system unmounted, its encryption closed, nothing copied) and
`a_closed_standard_output_is_not_an_error` (the program itself, its standard output closed).

**The log.** The Done page names it, and that the encryption password is asked for at every start. Right after the timing record, the program writes `/var/log/installer.log` into the new system (0644, root's):
every line it said, one each, up to and with the `TIMING` line, without the copy's progress (`INFO copied N%`) and step 8's (`PROGRESS`),
the last 5000 at most. No password is in it: the plan's passwords only go to chpasswd's and cryptsetup's standard input, and the program
never says them. When it cannot be written, a `WARN` line says so and the install goes on. Tested on the made-up computer
(`passwords_only_on_standard_input`: the file holds exactly what the program printed up to `TIMING`, without the progress, is
0644, and no file in the new system holds a password).

Tested in a QEMU/OVMF virtual machine: whole disk unencrypted (boots to a login, the account, groups,
language, time zone and sudo as chosen) and encrypted (GRUB asks the password once); manual mode beside a
Windows-like layout (its EFI partition kept, a new 40 GB / in the free space, encrypted): the EFI partition was not formatted,
GRUB went into EFI/Labyrinth without a fallback copy, and the system started to the login screen after one password in GRUB.

Known limit (GRUB): GRUB reads the encryption password with a US keyboard layout. With another layout (AZERTY, QWERTZ, Dvorak ...)
the same keys give other characters there. The disk page says so in amber under the password fields when the
chosen keyboard is not plain US. A GRUB keymap (`grub-kbdcomp`, with `ckbcomp` from CachyOS's repository) only works with GRUB's
`at_keyboard` input, which on many UEFI computers cannot read a USB keyboard at all: that would lock the person out, so it waits
for a test on real hardware.

## An unattended install in a virtual machine

For timing and testing the install in a virtual machine only. `yggdrasil-install-system --unattended` reads a whole plan (the
same JSON the window sends, without `"stage"`) from a drive of its own and gives it to the same program as if it had come on
standard input: the same checks, steps, programs and files, no second install path. When the OS asks for updates (`updates =
yes`, above), nobody is there to answer the window's question, so the install waits for them by itself, for at most 30 minutes,
and goes on without them after that. The plan may say `"updates": false` (none are fetched, not for a browser either) or `"updates": true` (they are
fetched on a metered connection, too); it cannot turn them on for an OS that does not ask for them. Tests:
`an_unattended_install_waits_for_the_updates_but_not_forever`, `a_plan_says_whether_an_unattended_install_gets_updates`. It refuses, with one `ERROR` line and
nothing run, unless all of these hold:

- the kernel command line has the word `yggdrasil.install=unattended`;
- the firmware says the computer is a virtual machine (DMI's maker or product name: QEMU/KVM, VirtualBox, VMware, Hyper-V,
  Xen, Parallels, Bochs), and so does `systemd-detect-virt --vm` where the medium has it;
- exactly one virtio drive has the serial `yggdrasil-plan`, and it holds the plan from its first byte (ended by a zero byte or
  the drive's end, within its first MiB);
- the plan does not name that drive as the disk to install onto.

Its unit, `yggdrasil-install-unattended.service` (in the yggdrasil-installer package), is enabled nowhere and has no
`[Install]` section: it starts only when the kernel command line also says `systemd.wants=yggdrasil-install-unattended.service`,
and its conditions repeat the boot parameter and a virtual machine. Its lines go to the journal and the console.

From QEMU with OVMF. An archiso medium boots with systemd-boot, which adds the SMBIOS type 11 string
`io.systemd.boot.kernel-cmdline-extra` to the kernel command line, so the boot menu is not edited:

```sh
# a whole plan for the virtual machine's first disk (/dev/vda)
cat > plan.json <<'END'
{"disk": "/dev/vda", "mode": "erase", "encrypt": false, "encrypt_password": "",
 "user": {"name": "Test", "login": "test", "password": "test-password"},
 "hostname": "vm-test", "timezone": "UTC", "locale": "en_US.UTF-8", "keymap": "us", "keymap_variant": ""}
END
cp plan.json plan.img && truncate -s 1M plan.img        # the plan drive: the JSON, then zero bytes
qemu-img create -f qcow2 disk.qcow2 80G
cp /usr/share/edk2/x64/OVMF_VARS.4m.fd vars.fd
qemu-system-x86_64 -enable-kvm -cpu host -smp 6 -m 6G -machine q35 \
  -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/x64/OVMF_CODE.4m.fd \
  -drive if=pflash,format=raw,file=vars.fd \
  -drive file=disk.qcow2,if=virtio,format=qcow2 \
  -drive file=plan.img,if=virtio,format=raw,readonly=on,serial=yggdrasil-plan \
  -drive file=the-medium.iso,media=cdrom,if=none,id=cd0,readonly=on -device ide-cd,drive=cd0,bootindex=0 \
  -smbios "type=11,value=io.systemd.boot.kernel-cmdline-extra=systemd.wants=yggdrasil-install-unattended.service yggdrasil.install=unattended"
```

The disk comes first, so it is `/dev/vda`, and the plan drive `/dev/vdb`. With a boot loader that does not read SMBIOS strings,
add both words to the end of the boot entry's kernel line instead. On the live system, `journalctl -b -u
yggdrasil-install-unattended -o cat` shows the install's lines; the `TIMING` line, and `/var/log/yggdrasil-install-timing.json`
on the installed disk, hold the timing. The virtual machine stays up afterwards; started again without the medium, it boots the
new system. Labyrinth's `scripts/vm/run-iso.sh` does all of this with `PLAN=plan.json`.

# Safe Mode

A desktop update that does not start should not leave a computer without a desktop. Safe Mode is the way back in: the login
screen offers **Safe-Mode** and **Safe-Mode w/ Network** beside **Yggdrasil** (F2 changes the session), and both start the
desktop that last worked, with as little else as possible. I wanted it to work as Windows' does: a stable version without
the last updates, with or without the network, and the same password as always.

## What it runs

- **The desktop that last worked.** The desktop's core programs (the compositor, the session's start, the panel, the idle
  watch, the lock, the password box, Settings, the login screen, the careful log-out and Safe Mode's own program) are kept
  in `/var/lib/yggdrasil/known-good`. Safe Mode puts that folder first, so those are the programs that run; anything the
  copy does not hold, and everything when no copy has been kept yet, is the installed program.
- **Default settings.** The session gets an empty settings folder, so nothing in `~/.config` is read: a setting that broke
  the desktop (a screen layout, a theme) cannot break this one. The real settings are left alone.
- **No start-up programs.** The autostart folder and the session's other services are not started. The panel, the password
  box and the idle watch run, so the screen still locks.
- **Software drawing.** The compositor draws without the graphics driver and programs are pointed at Mesa's software
  drawing. When the compositor cannot start that way it is started once more with the driver. The colour filters
  (Settings > Accessibility) are not shown in software drawing; Night light still is.
- **The network off**, unless the entry with network was chosen: networking is switched off before the desktop starts and
  back on when the session ends. Should the computer lose power in between, the next sign-in of any kind switches it back
  on. A network that was already off stays off. Where Heimdall holds the network off until someone signs in ("Connect
  before sign-in" off), it switches networking on a moment after the sign-in: Safe Mode waits for that (three seconds at
  most) and then switches it off, so the two do not undo each other. On a computer that uses a disk on the network it
  stays as it is ([below](#a-disk-on-the-network)).

Signing in is the login screen's, with the same password, and the screen locks as always. Safe Mode never asks less.

## The menu

The session opens a short menu in a terminal (`yggdrasil-safe menu` opens it again, in or outside Safe Mode):

1. **Undo the last update**: what the operating system offers for it (a `recovery` integration file,
   [INTEGRATIONS.md](INTEGRATIONS.md)). It asks for an administrator's password: in the password box, or, on a text console, in
   the terminal, where an account may have to be picked by its number first. A system that offers none has no entry 1.
   [What it goes back to](#what-the-undo-goes-back-to) is below.
2. **Turn the network on or off.** Not there on a computer that uses [a disk on the network](#a-disk-on-the-network).
3. **Open a terminal.**
4. **Reset desktop settings**: `~/.config/yggdrasil` is renamed to `yggdrasil.before-safe-mode-DATE`, so the next
   normal sign-in starts with the defaults and nothing is lost. It asks for a typed `yes`.
5. **Restart normally.** While programs are being updated it waits for them, as everywhere
   ([PANEL.md](PANEL.md#a-restart-while-programs-are-updated)); on a text console it says so and the menu stays.

## A disk on the network

Safe Mode switches the network with NetworkManager's own switch (`nmcli networking off`), and that takes every address the
computer has. A computer whose system is on a disk in another one (iSCSI, NVMe over TCP, an NFS root) loses its disk with it
and freezes. Switching on can do the same. So on such a computer neither Safe Mode nor its menu touches the switch: the network
stays as it is, also with the entry without network, the menu says so and has no entry 2, and the journal names the disk
(`journalctl --user -t yggdrasil-safe`).

What counts as such a disk, by the kernel's own files:

- any disk of a server that is connected: iSCSI, NVMe over a network, Fibre Channel over Ethernet, NBD, Ceph, DRBD, ATA over
  Ethernet, whatever is on it. What was not written yet would be lost with a data disk too;
- a server's shared folder (NFS, SMB, and the like) that holds the system or my home folder, a swap file, or a file that is used
  as a disk. One that is mounted elsewhere, `/mnt/music` say, does not count: it is away while the network is off. The exception
  is a system that lies over other folders or in a file (a live system from a stick, say): what is beneath cannot be told there, so
  any shared folder that is mounted counts;
- what Heimdall's gate found, where it holds the network off before a sign-in.

Safe Mode's own program is the installed one there, not the kept one: a kept one from before this would still touch the switch.
The rest of the desktop is the kept one as always.

Heimdall's gate can keep that one connection and cut the rest, before a sign-in. It is root, and starts NetworkManager anew for
it; Safe Mode does neither.

Networking that is off on such a computer since it was started is switched on without `nmcli`: stop NetworkManager, set
`NetworkingEnabled=true` in `/var/lib/NetworkManager/NetworkManager.state`, and start it again.

## What the undo goes back to

Not to the desktop kept for Safe Mode: those are two different things.

- **The undo** takes back the last update of the whole system. On Labyrinth OS the system goes back to the snapshot from right
  before that update, from the next restart on, also when I installed single programs since: they go with it. It says which
  snapshot that is before it asks. `run0 labyrinth-rollback list` shows the other snapshots, and `run0 labyrinth-rollback
  NUMBER` goes back to one of them.
- **The kept desktop** is only the desktop's core programs, from the last time somebody had used them for ten minutes when an
  update came to replace them. It runs in Safe Mode and changes nothing on the system.

On Labyrinth OS the kept copy is part of the system, so the undo takes it back as well. The snapshot is taken just before the
update's own copy is made: after the undo, Safe Mode has the copy from an earlier update (or none yet), until the next update
keeps a newer one.

## How the copy is kept

The copy must be a desktop somebody really used, never an update nobody has run:

1. A session that runs the installed programs marks them good once the desktop has run for ten minutes: one line for each
   program (its file's inode, size and time) in `~/.local/state/yggdrasil/desktop-proven`.
2. Right before the package manager replaces or removes one of the core programs, its hook runs `yggdrasil-safe keep
   --if-proven` as root. Only when the installed files are the ones somebody marked are they copied, written whole beside
   the old copy and swapped in. The update itself is never stopped by it.
3. So after an update the copy is the desktop from before it. When the updated desktop has run its ten minutes, the next
   update keeps that one.

`sudo yggdrasil-safe keep` keeps the installed desktop by hand; `yggdrasil-safe status` says what is kept.

The copy is root's. What a session writes is only compared, never run or copied from: root reads a mark only from a plain
file that belongs to that account (no links, no pipes, nothing long). A mark that lies can only make root keep the
installed package files early. A copy whose folders or programs anyone but root could change is treated as no copy.

## Trying it

```
cd packages/session
cargo test --lib known_good        # the mark, the hook's list, the copy and its swap, what makes a copy untrusted
cargo test --lib safe              # the session's environment and programs, the menu
cargo test --lib netdisk           # which disks and shares count as a disk on the network, in made-up /proc and /sys
cargo test --test safe_session     # whole Safe Mode sessions and the menu, with stand-ins for everything they start
```

In the test machine (`packages/compositor/tests/drm-vm.sh`), with the desktop installed from packages:
`drm-vm.sh safe` starts Safe Mode on the machine's screen as the login screen's entry does, `drm-vm.sh safe --network` the
one with network, `drm-vm.sh safe off` goes back to the normal session.

## The proof (in the test machine)

The desktop was installed from packages and used as a person would use it:

1. **The mark.** The normal session started at 21:05:25; at 21:15:25 its journal said "the desktop has run 600 s: its 10
   programs are marked good for Safe Mode".
2. **The update.** The panel's package was installed again through the package manager. Its output said that
   the installed desktop was saved for Safe Mode (10 programs). The copy was root's, 55 MB.
3. **The broken update.** The installed compositor was replaced by a program that only fails. The normal session: "the
   compositor ended after 0 s (status 1)", and no desktop.
4. **Safe Mode.** Started as the login screen's entry starts it: "Safe Mode with the copy kept 2026-11-29 21:15 (10
   programs)". The compositor, the panel, the idle watch and Safe Mode's own program ran from
   `/var/lib/yggdrasil/known-good/usr/bin`; the compositor's journal said "draws with software (pixman)"; the session
   target, the autostart folder's target and the graphical session's were inactive; the only programs of the session were
   its own three units and the menu; the settings folder was the empty one; and nothing of that was left in the user manager
   after the session.
5. **The menu.** "Open a terminal" opened one, as a unit of its own. "Restart normally" closed the windows and restarted
   the machine ("reboot, now that the session has ended").
6. **The repair.** Installing the compositor's package again, while the broken one was the installed one, did not replace
   the copy, and the output said why: nobody had used the installed desktop for ten minutes yet.

![Safe Mode in the test machine: the kept desktop with the menu](../assets/screenshots/safe-mode.png)

(The test machine has no NetworkManager and no `recovery` integration file, which is what the menu says there. Switching
the network off and on, a network that was off before, and a disk on the network are tried with stand-ins in
`tests/safe_session.rs`.)

The test machine found two faults that no test with stand-ins could: `systemctl stop` with several units stops none of them
when one is not loaded (so a sign-out left the session's targets active on a packaged install), and the careful log-out,
started from the menu, was ended together with the menu's window before it could restart the computer. Both are fixed and
held by tests.

On a machine with NVIDIA's driver, the terminal the menu opens in was tried on a compositor that draws in software (the
headless one, in a private folder, nothing on the running desktop): its window appeared, with and without Safe Mode's
variables for Mesa.

## Known limitations

- The copy holds programs, not the libraries they use. When an update of the system itself (a kernel, a graphics driver, a
  library) is what broke the desktop, the operating system's snapshots are the way back.
- The login screen is not started from the copy yet: when the login screen itself does not load, sign in on a text
  console (Ctrl+Alt+F3) and run `yggdrasil-safe session`.
- With an empty settings folder, other programs started in Safe Mode also start with their defaults.
- While the same account is signed in to another desktop session at the same time, polkit counts Safe Mode's programs to that
  one and refuses the password box: the undo then asks for the password in the menu's terminal.

# Agora's administrator helpers (Rust): pkg-root and the sudo stand-in

`/usr/lib/agora/pkg-root` runs one pacman command with administrator rights for Agora, so an install can be cancelled and
cleaned up, or the operating system's component command's root steps (below). What it began goes on when the desktop ends
("The service", below). Agora's sudo stand-in (`/usr/lib/agora/sudo`, given to yay; `src/bin/agora-sudo.rs`) runs it through pkexec:

    pkexec /usr/lib/agora/pkg-root CANCELFILE pacman OPTIONS... PACKAGES...

The stand-in sends every `pacman` command this way, so the password polkit remembers for pkg-root
(`org.yggdrasil.agora.packages`, a few minutes, for the program that asked) covers a whole yay run whoever started it: Agora
gives its cancel file (`AGORA_CANCEL_FILE`); without one (device offers, the first login's components, makepkg) the stand-in
names `/run/user/UID/agora/sudo-PID.cancel`, which nothing makes.

Agora answers its own installs' requests itself: the request handling (`command`, `asked`, `pkexec_args`) is in
the library (`src/sudo.rs`), shared by the stand-in and Agora, whose own broker serves every job, so polkit remembers one
password for all of Agora's installs (docs/MARKETPLACE.md). And `pkexec /usr/lib/agora/pkg-root --serve` is the helper Agora
keeps (src/serve.rs): requests on its standard input (`R N` and the arguments, each ended by a zero byte), each run as a fresh
pkg-root, what it prints back as `O N` frames and the exit code as `X CODE`; it ends 15 minutes after the last request, 30
after it started, or when its input closes.

    pkexec /usr/lib/agora/pkg-root CANCELFILE SNAP_PAC_SKIP=y pacman -S OPTIONS... PACKAGES...

is an install for which snap-pac takes no snapshots: the packages Agora installs after a full update belong to that update, and
its snapshot is the one to go back to (docs/CONTRACTS.md). It is written as snap-pac's manual has it for sudo, and it is an
argument because pkexec hands on nothing of the caller's environment. pkg-root takes the word only there, with this value and
only before a plain `-S`; it sets the variable for that pacman and for the one that takes a cancelled install back.

    pkexec /usr/lib/agora/pkg-root CANCELFILE component setup|teardown ID...

runs the operating system's component command (its `packages` integration's `component`, docs/INTEGRATIONS.md) as root:
`COMMAND setup ID...` (a component's setup commands, groups and services, once its packages are in) or `teardown ID...` (its
services switched off before they go). The stand-in sends `COMMAND setup|teardown ID...` here when COMMAND is that integration's,
so the remembered password covers a component's own steps. Only
the verb and plain ids (`a-z0-9._+-`, starting with a letter or digit, at most 64 characters) come from the caller; the program is
read from `/usr/share/yggdrasil/integrations` and `/etc/yggdrasil/integrations` (the same rules as everywhere: the first
`packages` integration, the administrator's file of the same name winning), and it must be one absolute path, with the
integration file and the program, and the folders they are in, root's and writable by no one else. It runs with `PATH`, `HOME`
(/root), `LANG` (C.UTF-8) and `SUDO_USER` (the user PKEXEC_UID names) only, no standard input, in a session of its own; a cancel
stops it (exit code 130), with nothing to undo. Any other command is `pkexec COMMAND...` and asks every time.

Its rules:

- only pacman, and only install (`-S`, `-U`), remove (`-R`, `-Rs`, `-Rns`), mark (`-D` with `--asdeps` or `--asexplicit`),
  and a full update (`-Syu`; there is no refresh of the package lists without one), one at a time, with a short list of plain
  options;
- `--config` may only name `/etc/pacman.conf`, `--ignore` only a plain list of names, `-U` only real package files
  (`/....pkg.tar.zst|xz|gz`); everything after `--` is a package name;
- the cancel file must be in the invoking user's runtime folder, `/run/user/PKEXEC_UID/agora/`, with no `..`.

While pacman runs (in a session of its own) the cancel file is looked for every 0.25 s. On cancel: SIGINT to pacman's
group (SIGHUP a second later, SIGKILL after ten minutes), the packages this run installed are removed (`pacman -Rns`), the
package files it downloaded deleted, and the exit code is 130. At both pacman ends after the package at hand and lets go of
its lock; SIGTERM left `/var/lib/pacman/db.lck` behind, on which the clean-up and every later install failed. SIGHUP is for a
pacman.conf that names a program to download with (`XferCommand`): while that runs pacman does not hear SIGINT, and goes on
with the next server. Otherwise pacman's own exit code is given back (for a signal, 256 minus its number). pacman speaks
English here (`LC_ALL=C.UTF-8`), whatever the desktop's language, because its words are read: by Agora for the bar and the
reason of a failure, and by the service below. Its cache folder is fixed: a root helper takes no path from its environment.

A package name or `--ignore` list that ends in a newline is refused.

## The service: the end of the desktop is not pacman's end

pkexec opens no session of its own, so a pacman that pkg-root started itself was part of the person's session. systemd kills
what is left of a session that ended, two minutes after a crash of the desktop or a sign-out at the latest: a full update cut
off in the middle, and maybe a computer that does not start any more. So pkg-root is two programs in one (`src/service.rs`):

- **The front** is what pkexec or `--serve` starts, with the arguments and the rules above. It writes the request into
  `/run/agora`, has systemd start `yggdrasil-agora-packages@ID.service` for it, prints what the service prints as it comes, and
  ends with its exit code. Who calls it sees no difference.
- **The service** (`data/yggdrasil-agora-packages@.service`, which runs `pkg-root --run ID`) takes the request, checks it again
  by the same rules, and does it. It has nothing of the session: its output is a file, its environment is fixed, and all it
  looks for in the person's folders is the cancel file. Nobody reaches it through pkexec, which always says who asked
  (`PKEXEC_UID`): `--run` is refused then.

The front does the work itself, as it always did, where systemd does not run the computer, when the service has not taken the
request within 10 seconds, for a mark (`-D`, which changes no package), and when pacman may ask something (no `--noconfirm`, or
a terminal as standard input). No install fails for want of the service.

What stands in `/run/agora` is a contract ([docs/CONTRACTS.md](../../docs/CONTRACTS.md), "Package transactions"). Root alone
writes there, and nobody can hold a transaction up: there is no lock on these files, and what the person's cancel file says is
not read, only that it is there.

- **Whether the service still runs** is asked of a named pipe that it holds open until it ends, however it ends. systemd is not
  asked, because an update of systemd starts it anew in the middle (`systemctl daemon-reexec`), which looks like an end to
  whoever waits for a unit. A service that is gone without having written its end was killed: the front says "it was killed
  before it was done", with the code 247.
- **When systemd stops the service** (`systemctl stop`, or a shutdown that nothing holds back), a pacman that has changed
  nothing yet is stopped as by a cancel. From its first hook on it is waited for, 30 minutes at most. The hooks before the
  packages are changes too: one takes the old kernel's start-up image away. What pacman printed last tells the two apart, and
  at words that pkg-root does not know it waits. At a shutdown the unit is stopped before the network, the remote file systems
  and /boot. `systemctl isolate` does not stop it. A component's setup is stopped as by a cancel.
- **Afterwards** nothing of the unit stays loaded, and a pacman that ended with an error is no failed unit. A program that is
  killed for its memory in the middle of an update (a driver's build in a hook) does not end the update with it.

A front that waits for a silent pacman takes 10 ms of processor time in 30 seconds.

What is not covered: yay's builds and Flatpak run in the person's session and end with it. They change nothing of the system
(what yay installs goes through pkg-root). A pacman in a terminal ends with the session too. And a /boot that is mounted only on
demand, and is not mounted when a shutdown begins, cannot be mounted any more while pacman is waited for.

## The broker: one password for a whole install

    /usr/lib/agora/sudo --broker -- COMMAND...

polkit remembers a password for the one program that asked. A component's install has two that ask (the component command,
and the yay it starts for parts from the AUR), so it asked twice. As a broker, the stand-in starts COMMAND as its child with
`AGORA_SUDO_BROKER` naming a socket in the user's runtime folder (`agora/broker-PID.sock`, the user's alone); every stand-in
started under it sends its arguments there, and the broker starts pkexec for it and gives back pkexec's exit code. One
program asks for the whole install, and the password box comes up once (again only if a build outlasts polkit's few
minutes). Agora (components) and the device offers start the component command this way; a caller from another package
checks `sudo --can` (it prints `broker`) first, since an older stand-in would take `--broker` for one of sudo's options.

- A request is served only from the same user and from a program started, however far down, by COMMAND. Any other gets
  exit code 126 and nothing is started for it.
- What is asked for is checked as always: pacman and a component's setup go through pkg-root.
- Without a runtime folder to listen in, COMMAND runs all the same and each stand-in under it asks for itself. A stand-in
  whose broker is gone asks for itself; one that reached a broker never does, whatever goes wrong.

## Tests

`cargo test`: pkg-root's rules, hostile arguments, pacman's exit codes,
and the cancels and the service in a user and mount namespace of their own (`tests/sandbox.sh`: a made-up `/run` and pacman
cache, for that process tree only; skipped where `unshare -rm` is not allowed).

The service (`tests/pkg_root.rs`, with a stand-in for systemctl that starts the service's part as the unit does): who asks gets
the same lines in the same order and the same exit codes with it and without it, through `--serve` too. pacman goes on when
who asked is killed, and a cancel still reaches it. Without systemd, when the start is refused and when the service comes too
late, pacman runs once all the same. A request that is odd, cut or another account's, and an ID that is a path, start nothing.
A stop before and after pacman's first change, a service that was killed, and who may write in the folder whatever umask came
along are tested too.

On a real systemd, by hand (it needs podman, so CI does not run it; about five minutes):

    cargo build --release
    tests/real-systemd.sh ../../target/release/pkg-root

This is the unit in a container, with a made-up pacman that prints like the real one and takes a minute. The control group of
who asked is killed in the middle: pacman comes to its end, which is written down. Without the unit it was killed at its second
package. `daemon-reexec` and `daemon-reload` in the middle are no end. A cancel after the session's end takes the install back.
A stop before the first change takes a second, a later one waits for pacman, and `systemctl isolate` ends who asked and not
pacman. After `systemctl poweroff` pacman still writes its last line, with /boot mounted and the network up. I ran the unit
there with the real pacman 7.1 too, on small packages made for it: an install, a package that does not exist, a cancel, and a
stop during the download and in the first hook.

The component form: the integration file and program checks (another owner, a folder or file anyone can write, a
relative path, a path with arguments or `..`, no integration), the verb and id checks, a stand-in component command run with
nothing of the caller's environment (its arguments, environment and exit code written down), a cancel that stops it (130), and
through the program itself its refusals before anything of the system is read. The sudo stand-in's tests check which commands
go through pkg-root (pacman always, the component command's setup and teardown) and which do not.

The install without snapshots: only with `-S`, refused with anything else, and the variable reaches pacman, also the one that
takes a cancelled install back, and no other install.

The broker (`tests/broker.rs`, with a stand-in pkexec that writes down which program started it): a component command that
asks itself and through a yay under it gets every request made by one program, the broker; each request's exit code goes
back to who asked; a program outside the install is refused and nothing is started; without a broker, or with one that is
gone, the stand-in asks itself as before.


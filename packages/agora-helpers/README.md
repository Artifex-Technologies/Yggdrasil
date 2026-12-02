# Agora's administrator helpers (Rust): pkg-root and the sudo stand-in

`/usr/lib/agora/pkg-root` runs one pacman command with administrator rights for Agora, so an install can be cancelled and
cleaned up, or the operating system's component command's root steps (below). Agora's sudo stand-in (`/usr/lib/agora/sudo`, given to yay; `src/bin/agora-sudo.rs`, a shell script until
2026-11-12, 9 of 9 cases the same in `tools/parity-shell-ports.py`) runs it through pkexec:

    pkexec /usr/lib/agora/pkg-root CANCELFILE pacman OPTIONS... PACKAGES...

The stand-in sends every `pacman` command this way, so the password polkit remembers for pkg-root
(`org.yggdrasil.agora.packages`, a few minutes, for the program that asked) covers a whole yay run whoever started it: Agora
gives its cancel file (`AGORA_CANCEL_FILE`); without one (device offers, the first login's components, makepkg) the stand-in
names `/run/user/UID/agora/sudo-PID.cancel`, which nothing makes. Until 2026-11-27 pacman went through pkg-root only with
Agora's cancel file, and a device offer's Razer install asked for the password at each of yay's steps.

Agora answers its own installs' requests itself (2026-12-01): the request handling (`command`, `asked`, `pkexec_args`) is in
the library (`src/sudo.rs`), shared by the stand-in and Agora, whose own broker serves every job, so polkit remembers one
password for all of Agora's installs (docs/MARKETPLACE.md). And `pkexec /usr/lib/agora/pkg-root --serve` is the helper Agora
keeps (src/serve.rs): requests on its standard input (`R N` and the arguments, each ended by a zero byte), each run as a fresh
pkg-root, what it prints back as `O N` frames and the exit code as `X CODE`; it ends 15 minutes after the last request, 30
after it started, or when its input closes.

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

It replaces the Python script `packages/market/helpers/pkg-root` with the same rules:

- only pacman, and only install (`-S`, `-U`), remove (`-R`, `-Rs`, `-Rns`), mark (`-D` with `--asdeps` or `--asexplicit`),
  and a refresh that is always a full upgrade (`-S -y` becomes `-Syu`), one at a time, with a short list of plain options;
- `--config` may only name `/etc/pacman.conf`, `--ignore` only a plain list of names, `-U` only real package files
  (`/....pkg.tar.zst|xz|gz`); everything after `--` is a package name;
- the cancel file must be in the invoking user's runtime folder, `/run/user/PKEXEC_UID/agora/`, with no `..`.

While pacman runs (in a session of its own) the cancel file is looked for every 0.25 s. On cancel: SIGTERM to pacman's
group (SIGKILL after 15 s), the packages this run installed are removed (`pacman -Rns`), the package files it downloaded
deleted, and the exit code is 130. Otherwise pacman's own exit code is given back (for a signal, 256 minus its number, as
Python's `sys.exit(-N)` gave). Its cache folder is fixed: a root helper takes no path from its environment.

Not 1:1: a package name or `--ignore` list that ends in a newline passed the script's patterns (`$` matches before a final
newline in Python); here it is refused.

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

## Tests and parity

`cargo test`: the script's 12 tests (`tests/test_agora_pkg_root.py`) carried over, hostile arguments, pacman's exit codes,
and two cancels run in a user and mount namespace of their own (`tests/sandbox.sh`: an empty `/run/user` and a scratch
pacman cache, for that process tree only; skipped where `unshare -rm` is not allowed).

The component form (2026-11-27): the integration file and program checks (another owner, a folder or file anyone can write, a
relative path, a path with arguments or `..`, no integration), the verb and id checks, a stand-in component command run with
nothing of the caller's environment (its arguments, environment and exit code written down), a cancel that stops it (130), and
through the program itself its refusals before anything of the system is read. The sudo stand-in's tests check which commands
go through pkg-root (pacman always, the component command's setup and teardown) and which do not.

The broker (`tests/broker.rs`, with a stand-in pkexec that writes down which program started it): a component command that
asks itself and through a yay under it gets every request made by one program, the broker; each request's exit code goes
back to who asked; a program outside the install is refused and nothing is started; without a broker, or with one that is
gone, the stand-in asks itself as before.

`parity/compare.py` runs it and the script on the same cases in that sandbox, with a stand-in pacman: refusals, the shapes
yay sends, pacman failing or killed, cancels before, during and just after a run. Exit code, output, pacman's calls, the
installed list and the cache folder must be the same.

    cargo build --release && python3 parity/compare.py [-v]

## Why Rust: measured

Measured on 2026-11-11 with `tools/bench-port.py` against the Python script from git, with a stand-in pacman (the install in
the parity script's namespace sandbox), on my desktop (16 threads). Method and every case: [docs/PORT_NUMBERS.md](../../docs/PORT_NUMBERS.md).

| Metric | Python | Rust | Change |
| --- | --- | --- | --- |
| a refused command, wall time | 20.0 ms | 0.44 ms | −98 %, 19.5 ms faster |
| an install (stand-in pacman), wall time | 273 ms | 252 ms | −8 %, 20.9 ms faster |
| an install, CPU time | 23.3 ms | 2.47 ms | −89 %, 20.9 ms less |
| peak memory | 12.8–12.9 MB | 2.4–4.3 MB | −67 to −81 % |
| on disk | 5.7 KB script (+ Python, 75 MB) | 363 KB | +357 KB; Agora no longer needs Python |

Both look for the cancel file every 0.25 s while pacman runs, so an install takes at least 250 ms either way.

More accurate:

- A package name or `--ignore` list ending in a newline passed the script's patterns (Python's `$` matches before a final
  newline); it is refused now.
- Parity: 136 cases in the sandbox (refusals, yay's shapes, pacman failing or killed, cancels before, during and just after
  a run): all the same.
- Tests: the script's 12 carried over, 5 on hostile arguments and cancel files, pacman's exit codes, and two cancels in a
  namespace of their own.

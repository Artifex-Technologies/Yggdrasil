# Event Viewer

Yggdrasil's event viewer (`yggdrasil-events`): Windows' Event Viewer for the Linux journal, in the desktop's look (light or
dark, the accent colour, text size and high contrast from Settings). It opens from Minos's top-left menu, the start menu and
Settings > System > Tools. ULogViewer's look (lines coloured by level, a details pane, quick filters, live tail) was the
reference for ideas; no code is taken from it.

| | |
| --- | --- |
| ![The Event Viewer, System](../../assets/screenshots/events.png) | ![The Event Viewer, Security, an entry open](../../assets/screenshots/events-security.png) |
| *System: every level, newest first (made-up entries).* | *Security: sign-ins, sudo and polkit, one entry's details open below.* |
| ![The Event Viewer, Setup, light](../../assets/screenshots/events-setup-light.png) | ![The Event Viewer, Problems](../../assets/screenshots/events-problems.png) |
| *Setup: pacman's log, in the light style.* | *Problems: each error and crash of the last 30 days once.* |

## The logs

| Windows Event Viewer | Here | Read from |
|:--|:--|:--|
| System | System | the system journal (`journalctl --system`) |
| Application | Application | this account's journal: its programs and user services (`journalctl --user`) |
| Security | Security | the auth and authpriv facilities, and sudo, su, run0, pkexec, polkit, sshd, logind, login, greetd, faillock, the password checks and the account tools; plus what a security monitor's integration adds (`events`, docs/INTEGRATIONS.md) |
| Setup | Setup | pacman's log, /var/log/pacman.log (read from its end, a page at a time) |
| (none) | Kernel | the kernel's messages (`_TRANSPORT=kernel`) |
| Applications and Services Logs | Desktop, Services | one log for each desktop program (Session, Compositor, Panel, Minos, Settings, Agora, Lock and idle: their SYSLOG_IDENTIFIER) and one for each systemd service, the system's and yours (listed by `systemctl list-units` when Services is opened) |

Levels are Windows' five, from journald's priority: Critical (0-2), Error (3), Warning (4), Information (5-6) and Verbose (7);
pacman's lines are Error or Warning when they say so, Verbose for an install script's output, Information otherwise. Each level
has a mark of its own shape (a filled disc, a ring with "!", a triangle, a ring with "i", a dot) as well as its colour.

## Problems

The page Problems (at the top of the sidebar, or `yggdrasil-events problems`) shows every error, critical entry and crash of the last
30 days once: its newest text, its program, when it came first and last, a small bar for each day (each step ten times as many), and
how often it came. A click, or Enter, opens its entries.

- **What is one problem**: the same program and the same first line, whatever its numbers, times, versions, addresses in memory
  and on the network, UUIDs and process IDs. A crash is one problem for each program and signal (from systemd-coredump's entries).
- **Containers are left out**: Podman and Docker put down all of a container's error output as errors, also what is none, such as
  the progress of a build. It is in System and Application as before.
- **New** came first after the last update began: the last transaction in pacman's log that was completed and changed the version
  of a package. It is said only when that was in these 30 days and the journal goes back further.
- **Mark as solved** takes a problem off the list (the switch "Solved ones too" shows it). When it happens again it is back at the
  top as **Came back**.
- Everything stays on this computer. The journal is read when the page is opened or refreshed, and what was read is let go when
  another log is opened. A mark is a fingerprint and a time in `~/.local/state/yggdrasil/events-solved`: no text of the journal is
  written down.

## What it does

- **Filters**: the five levels (journalctl's `--priority` for their range, the levels in between dropped here), the boot (this
  boot, an earlier one by its start, or all), the time (last hour, 24 hours, 7 days), and Find: typing filters what is loaded
  (message, source, unit), Enter asks journalctl for it in the whole log (`--grep`, any case).
- **Details**: the selected entry below the list: its message (selectable), time with the offset from UTC, level and priority,
  source, unit, process, user ID, event ID (MESSAGE_ID), transport and boot, and All fields, every field of the entry. Copy puts
  the entry with every field on the clipboard. ↑ ↓ move the selection.
- **Live**: on this boot's journal, new entries come in at the top while Live is on (`journalctl --follow`, from the newest
  entry shown). Its reader stops by itself when the window does not draw what came in for 10 seconds (minimized or covered) and
  starts again after the newest entry shown when the window is drawn, so nothing is missed and nothing runs for a hidden window.
- **Export**: the entries shown (the log with its filters) to a text, JSON (every field) or CSV file through the desktop's file
  chooser (the FileChooser portal). A CSV cell starting with = + - @ gets a leading ' so a spreadsheet does not run it.
- **Permission**: without the systemd-journal or wheel group journalctl shows only your own entries; the System, Security and
  Kernel logs then say so in one line, with the group to ask for. Nothing asks for a password, and logs are never cleared
  (that needs root and destroys evidence).

Every text from the journal is treated as hostile: terminal colour codes, control characters and the characters that reverse
the writing direction are taken out before it is shown or exported.

## Light

It reads a page of 500 entries at a time (Load older for the next), and only what the open log, boot and filters ask for; the
list draws only the rows on screen and keeps at most 20,000. Nothing polls: a page is one journalctl run on a thread of its
own, live tail is a journalctl child waiting on the journal, stopped when Live is switched off, another log or boot is chosen,
the window is hidden or closed. Problems reads the month once, with the few fields it needs, and keeps the problems and not their
entries: a made-up journal of 103 MB with 218,000 errors takes 0.9 s in a release build. At most 5,000 different ones are kept.

## Tests and pictures

`cargo test`: journalctl's JSON (bytes, repeated fields, missing ones, the source's fallbacks), the levels and their priority
range, each log's matches and the journalctl arguments made from the same table, an integration's matches that can never be
options, pacman's log lines and reading it from its end a page at a time, boots and services from journalctl and systemctl,
the permission lines, live tail (a stand-in for journalctl: new entries handed over, the levels not ticked left out, the reader
stopped when what came in is not drawn), and the text, JSON and CSV exports; for Problems which lines are one problem and which
are not, the last update in pacman's log, the days across a clock change, the marks, and the page itself by the keys and as a screen
reader finds it. All of it on made-up lines.

`yggdrasil-events --demo [system|security|setup|problems|...]` (a debug build only) shows made-up entries (`tests/fixtures/journal.jsonl`,
`problems.jsonl` and `pacman.log`: the account "example" on "computer") and runs nothing; `scripts/screenshots.sh --only events` takes the
pictures with it on the headless compositor.

## Known limitations

- Problems that differ only in a number are one ("error -5" and "error -110"), and a made-up name without digits makes two of one.
- There are no saved custom views, and it reads this computer's logs only.
- Services lists the units systemd has loaded now; a unit that ran once and is gone is found through its program in System.

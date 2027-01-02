# Integrations: how an operating system plugs into Yggdrasil

Yggdrasil never names an operating system or its programs. What an OS adds (an assistant, a security monitor, a package backend,
its branding) it describes in **integration files**; Yggdrasil reads them and shows the matching features. With no file,
the feature is simply not there: Yggdrasil works on its own.

## A program that is not installed leaves no trace

An integration with an optional program that is not installed, or not set up, is hidden entirely: in Settings, the top bar,
the dock, Minos, the start menu, the lock and login screens and every other Yggdrasil program. Never a greyed-out row, a
switch that cannot be moved or a line saying what is missing: the option is simply not drawn. This holds for Proton's apps,
Steam, Spotify, OpenRGB, ckb-next, the Claude app, Sarina, Heimdall, Limbo, the device tools (Razer, Logitech ...), cloud
drives, and for the programs a feature of Yggdrasil's own needs (rclone for cloud drives, CUPS for Printers, ufw for the
Firewall, Snapper for Restore points, ffmpeg for the camera's preview).

Two cases are different, and stay visible:

- **Installed, but unavailable right now** (offline, a device unplugged, a service stopped): the option stays and says so
  in plain words, with a way to fix it where there is one ("OpenRazer isn't running", with Start).
- **Offers**: what exists so that a person can find something to install: Agora's listings, the installer's optional parts,
  the device-software offers, and rows whose whole purpose is installing something (Settings > Software update's Firmware
  updates, Games' lsfg-vk "Get it in Agora", Minos' "Partition with GParted (installs it)").

A feature that uses another program checks for it before drawing its option, and its tests draw both: with the program the
option is there, without it nothing of it is. A package can lean on the same rule: a top bar add-on whose program is not
installed is left out (`bar-item`, below), and so is a desktop entry whose `TryExec` program is not installed (not in the
start menu, its search or the dock), which suits an app that only fronts another one.

## Where

- `/usr/share/yggdrasil/integrations/*.conf`: shipped by the operating system's packages.
- `/etc/yggdrasil/integrations/*.conf`: the administrator's additions or overrides (same name wins).

One file per integration, plain `key = value` lines (`#` comments), the same style as Yggdrasil's other settings. Unknown keys are
ignored, so an older Yggdrasil ignores newer keys. Every command is run directly (no shell), with arguments split on spaces; a value
that is a path must be absolute.

## Kinds

Each file starts with `kind = ...`.

### `assistant` (a voice or chat assistant)

```
kind = assistant
name = Sarina                      # shown in the panel, Fylgja and Settings
ask = /usr/bin/labyrinth-sarina-ask              # talk key (tap to talk hands-free, tap again to end): the recording's path is added as the last argument; prints the answer
speak = /usr/bin/labyrinth-sarina-speak          # reads text aloud (text on standard input); `--stop` stops it
warm = /usr/bin/labyrinth-sarina-warm            # optional: wake the model while you are still talking
rest = /usr/bin/labyrinth-sarina-rest            # optional: leave the graphics card to a game, below
runtime = labyrinth-sarina         # folder in $XDG_RUNTIME_DIR where it reports speaking.pid and conversations (conv-ID.session)
shortcut = Super+S                 # the talk key Yggdrasil registers, a tap starts a hands-free conversation, a tap ends it (Ctrl+Alt+S is a second way in)
question = /usr/local/bin/labyrinth-ask-sarina --voice   # optional: a typed question, added as the last argument; prints the answer; should only read
crash_question = The program {program} just crashed ({signal}). Look into it: ...   # optional: how the crash watch asks
update_verdict = /var/lib/sarina/update-verdict   # optional: its verdict on the available system updates, below
```

With `update_verdict`, Settings > General > Software update reads the file each time it shows the updates: the first line is
`approved` or `held`, then one `name old -> new` line per update the assistant tried in a Limbo guest. It counts only when
those lines are exactly the updates available now; "approved" turns Check for updates into Install updates (which opens
Agora's Updates). Without the key the page says nothing about it.

A game gets the graphics card. While one runs (game time, docs/GAME_TIME.md), the panel runs `rest` once, when the game's first
window appears, and again when a spoken question is over, however it ended; between the questions of one conversation it does not.
The command gives back at once what the assistant holds of the card's memory; its next question may load it again. The panel only
looks when a window appears or a conversation ends, never on a timer.

Yggdrasil owns the key, the recording, Fylgja's listening and speaking animation and the answer card; the assistant owns the rest.
Its settings are declared with the controls below and appear on Settings' Assistant page.

With `question`, the crash watch (`yggdrasil-crashwatch`, packages/crashwatch) offers "Ask NAME" on its crash notices and runs
it, in the home folder, with `crash_question` (`{program}` and `{signal}` filled in) or a plain question of its own. Without
`question` (or without an assistant), crash notices offer nothing.

### `packages` (how Agora installs software)

```
kind = packages
name = Labyrinth                   # whose catalog it is: "Reviewed by Labyrinth"
catalog = /usr/share/labyrinth/agora/catalog.json     # the OS's reviewed catalog (format: docs/MARKETPLACE.md)
components = /usr/share/labyrinth/components.json     # the OS's own optional software (id and packages of each)
component = /usr/bin/labyrinth-apps                   # run with `install ID` or `remove ID`; AGORA_SUDO names a password-box sudo
own_builds = /usr/share/labyrinth/pkgbuilds           # one folder per package the OS builds itself: never updated from the AUR
edition = labyrinth                # optional: which entries of a shared catalog apply (default: ID in /etc/os-release)
devices = /usr/share/labyrinth/installer-extras.json  # optional: the device list (the installer's extras format, INSTALLER.md)
first_login = /var/lib/labyrinth/first-login-components.json   # optional: what the OS still installs by itself at the first login
joined = /usr/bin/labyrinth-apps joined               # optional: prints the packages that belong to the OS and that an update shall bring here
base = /usr/share/labyrinth/packages.base             # optional: the packages every install has, one name a line, # for comments
security = https://example.org/security.json          # optional: the security holes the OS's own packages have closed
security_key = /usr/share/pacman/keyrings/labyrinth.gpg # the key it is signed with
```

Without one, Agora lists only the sources the user adds (each marked as not reviewed) and Flathub.

The component command gets Agora's sudo stand-in as AGORA_SUDO and runs its root steps through it. Its pacman commands, and
`COMPONENT setup ID...` / `COMPONENT teardown ID...` (a component's own root steps after its packages are in and before they
go: setup commands, groups, services), go through Agora's root helper, whose password polkit remembers a few minutes for the
program that asked. Agora and the device offers start the component command under that stand-in as a broker (`sudo --broker --
COMMAND install ID`; packages/agora-helpers/README.md), which makes every request in the install, so one install asks once.
The helper runs `setup` and `teardown` as root, in a service of the system and not in the user's session
([CONTRACTS.md](CONTRACTS.md), "Package transactions"), with SUDO_USER (the user who asked) and nothing else of the caller's
environment, and only for the integration's own `component` (one absolute path; the integration file and the program root's and
writable by no one else) with plain ids. Every account of the computer can read what they print. Anything else the command runs
through AGORA_SUDO asks every time.

With `devices`, the installed system offers device software by itself (packages/device-offers/README.md): when it comes online,
when a USB device is plugged in and at sign-in, the entries whose `chosen_if_usb` / `usb_kind` / `chosen_if_machine` match this
computer, whose `needs` this system meets ([CONTRACTS.md](CONTRACTS.md)) and whose components are not installed are offered in one notification (Install, through `component install ID...` and
AGORA_SUDO; or Don't ask again). Components in the `first_login` list are left to the OS. The list is the installer's own file, so
the devices are named in one place.

With `security` and `security_key`, Agora marks the updates that close a security hole. The list has the format of Arch's security
tracker (`name`, `packages`, `status`, `severity`, `type`, `fixed`), with `type` as the sentence people read, and a detached
signature beside it at the same address with `.sig` after it. The address has to begin with `https://`, and the key file is one that
`gpgv` reads. A list without a good signature is not used.

With `joined`, a system that was installed earlier also gets what became part of the OS later: an update brings newer versions
of the packages a system has, never a package that is new to it. The command prints those packages, one name a line, and
nothing when there are none. What must stay away is the command's to know, and it leaves that out: what was removed on this
system, a package that would bring something removed back because it needs it, and what `IgnorePkg` or `IgnoreGroup` in
`/etc/pacman.conf` names (the install answers pacman's questions with yes, the one about an ignored package too). When it cannot
tell, it says why on standard error and ends with an exit code other than 0, and nothing it printed counts. Agora runs it
directly, as the signed-in user, at each look for updates and again after a full update, because the command and what it knows
come with updates too. Of what it prints, plain package names that a repository has count; Agora's Updates page lists them and
its full update installs them after the repositories' packages ([MARKETPLACE.md](MARKETPLACE.md), "Updates"). Settings runs it
with each check of Software update and says how many wait when there is no update. The key may stand in a `packages` file of its own beside the one that
names the catalog, for an OS whose command comes with another package than that file (Labyrinth's is `labyrinth-tools.conf`): the
first file that has the key counts, and Agora reads the other keys from the first `packages` file, so this one is named to sort
after it.

With `base`, Agora's list of installed apps ([MARKETPLACE.md](MARKETPLACE.md), "Take your apps with you") leaves those packages out:
another computer with this system has them. Without it they stand among the list's other packages, which are not ticked when it is
opened. The first `packages` file that has the key counts.

### `security` (a security monitor)

```
kind = security
name = Heimdall
api = http://127.0.0.1:8930                # GET /healthz answers "ok"; GET /v1/alerts?n=N lists alerts. Loopback addresses only
scan = /usr/local/bin/labyrinth-security-setting scan   # + a folder; prints "INFECTED path: Signature" lines and a "scanned ..." line
quarantine = /usr/bin/labyrinth-quarantine              # `list --json`, `restore ID`, `delete ID`
distress = /usr/bin/labyrinth-distress     # optional: the distress password's root helper (run with pkexec), Settings and the lock screen
distress_set = /etc/labyrinth/distress.json   # when this exists, a wrong password at the lock screen is shown to the helper
contained = /etc/heimdall/contained        # optional: when this file exists the assistant is contained (JSON "reason", "level"); Settings and the assistant's window say so
release = /usr/bin/heimdalld contain release   # run with pkexec: put back the approved files and lift the lock
held_release = /usr/bin/heimdalld immunity release   # optional: its own quarantine (GET /v1/quarantine on the api); run with pkexec + ID
held_confirm = /usr/bin/heimdalld immunity confirm   # with held_release: "It's malware" for a held file (pkexec + ID)
devices_scan = /usr/bin/systemctl start heimdall-lan-scan.service   # optional: Wi-Fi & network > Devices (the list is GET /v1/lan/devices on the api); this looks again now
devices_kind = /usr/bin/heimdalld lan kind   # optional, with devices_scan: run with pkexec + MAC KIND (or "guess"): what the owner says a device is
devices_look = /usr/bin/heimdalld lan look   # optional, with devices_scan: run as the user (no password) + --wait SECONDS UUID: one listen-only look at a network the monitor keeps no list for; prints JSON
wifi_check = /usr/bin/heimdalld wifi-health --json   # optional: Wi-Fi & network > Wi-Fi checks; Settings adds --speed for the download test; prints the report as JSON
scan_exclude = %h/.config/labyrinth/scan-exclude   # optional: what the OS's automatic scans skip, one folder, file or pattern per line (# starts a comment line); Settings > Security lists it with Add and Remove
switch.a_auto_quarantine = Automatically quarantine malware | ... | /usr/local/bin/labyrinth-security-setting auto-quarantine
events = _SYSTEMD_UNIT=heimdall.service   # optional: journal matches (FIELD=value, space-separated) the Event Viewer adds to its Security log
```

An alert is `{"time": RFC 3339, "detector_id", "severity": "info" | "warning" | "critical", "summary", "event": {"Fields": {...}}}`
(`process`, `remote_addr`, `remote_port` and `app` are used when present). Its optional `explain` (`{"what", "serious", "done",
"do"}`) is shown under Explain; its `explain.attack` (`[{"id", "name"}]`, the MITRE ATT&CK techniques the check watches for,
Heimdall) is shown there as the names with the ID beside them, small. A click on an ID opens
`https://attack.mitre.org/techniques/<ID with "." as "/">/`; nothing is fetched otherwise. Both are untrusted: an ID that is not
`T` and four digits (with `.` and three more for a sub-technique) is dropped, a name is plain text without control or direction
characters, at most 120 characters, and at most 8 are shown. The panel turns them into notifications under `name`
(Settings > Notifications chooses how many; a critical one raised before the sign-in too, once, unless `GET /v1/quarantine` lists
the file it names in `sha256` as `released`, or as `immune` with a later `confirmed`); a monitor that raises a critical alert again
for what it already told gives both the same `since` in its fields, or it pops up again; Settings > Security gets a page named `name` with the state, alerts, new connections,
the quarantine, the scan, what the automatic scans skip (`scan_exclude`: Settings edits the user's own file itself, keeping its
comment lines, and leaves a file that is not UTF-8 alone), the declared controls and, while the assistant is contained, a "Restore and release" button, and what the monitor holds in its own quarantine with Release and It's malware. Each part appears only when its key is there.

With `events`, the Event Viewer (`yggdrasil-events`) adds the monitor's own journal entries to its Security log: each word is a
journal match, `FIELD=value` with an upper-case field name (any one of them matches); anything else is ignored, so the file can
never hand journalctl an option.

With `devices_scan`, Settings > Wi-Fi & network gets **Devices** (under This network, on the connected network's own page): `GET /v1/lan/devices` answers `{"networks": [{"uuid", "ssid",
"last_scan", "devices": [{"mac", "ip", "name", "vendor", "model", "kind", "services", "private_mac", "first_seen",
"last_seen"}]}], "status", "status_uuid"}` (`kind`: router, this, tv, speaker, printer, phone, computer, console, smart, private,
other; `owner_kind`, when present: what the owner said it is, shown over `kind`; `status`: scanned, not_trusted, router_changed,
offline). With `devices_kind`, a device's page offers "This device is" (tv, phone, computer, console, speaker, printer, smart,
router, other, or back to the guess); Settings runs `pkexec` with the command, the hardware address and the word, then reads
the list again. With `devices_look`, a connected network the list does not cover (any network but home) gets Devices too: when
its page opens, Settings runs the command as the user with `--wait 8` and the connection's UUID, once, and shows what it heard
(`{"status": "looked" | "offline", "name", "mdns": "listened" | "not_member" | "busy", "listened", "devices": [{"mac", "ip",
"name", "vendor", "model", "kind", "services", "private_mac"}]}`; `mac` is empty for a device heard but never talked with).
The command must only listen and must write nothing; Settings keeps the answer only while the page is open, and **Listen
again** runs it once more. Beside it, under **Asked about your computer**, Settings lists the monitor's `lan-watch` alerts of event kind
`wifi_inbound` from the last hour whose `fields.iface` is the look's `interface` (`src`, `src_mac`, `proto`, `dst_port`,
`icmp_type`; the router's, `router` "true", left out), one per address. With `wifi_check`, it gets **Wi-Fi checks** (there too): the command prints
`{"connected", "summary", "verdict": "good" | "warn" | "bad", "link": {"ssid", "band", "channel", "width", "signal_dbm",
"rx_mbps", "tx_mbps"}, "findings": [{"check", "status": "good" | "info" | "warn" | "bad", "title", "detail"}]}`. A monitor's
new-device alert (`detector_id` "lan-watch", `event_kind` "new_lan_device") opens Devices when clicked.

### `bar-item` (a bar add-on)

```
kind = bar-item
name = Agents
command = /usr/bin/yggdrasil-agent-usage --agents   # prints one JSON object (below)
interval = 600                                       # seconds between runs, at least 60; it also runs when its card is opened
```

The panel runs the command on a thread of its own (30-second limit, 64 KiB of output) and shows a pill in the top bar; a click opens
its card. The command prints `{"text": "...", "state": "ok" | "warn" | "alert" | "off", "lines": [{"title", "value", "percent"
(0-100, draws a meter), "note", "alert"}], "help": "..."}`. "off" or no text hides the pill; warn is amber, alert red. Text is
drawn as given (cut short, control characters removed; a line's own rows below): an add-on can show things, never run anything through the panel. Add-ons
are installed as packages (Agora lists them under Plugins), so removing the package removes the pill; an add-on that names a
program (`command`, `open`, `act`, `settings`) that is not there is left out of the bar and of Settings. Settings > Appearance > Top bar
and dock lists every add-on with a switch: one switched off is hidden and its program is not run, without removing it (the ids are
in `~/.config/yggdrasil/bar-hidden`, one per line; the panel reads the list again when it changes;
`proton-vpn` in it hides Proton VPN's state, [PANEL.md](PANEL.md)). The one that is a sign (the screen sharing item, below) has no
switch. Where the bar has no room for everything, an add-on with an icon first shows that alone
and then goes behind the bar's arrow; one without goes there at once ([PANEL.md](PANEL.md), "When the bar is full"). A panel started with
`YGGDRASIL_PANEL_ADDONS=FOLDER` reads the integration files it uses from that folder alone: its add-ons, the security monitor, the
assistant and the app launcher (the tests give one of their own, so neither a program nor a warning of the computer they run on
gets into a test).

A `command` add-on can also name folders to watch, so it is run when something changes instead of on a short interval:

```
watch = %h/.claude/sessions /var/lib/x/sessions   # absolute (%h is the home folder), at most 8
```

A file written, made or removed in one runs the command again, at most once a minute (a folder that is not there yet is waited
for). The folders are watched with inotify, never looked at on a timer, so `interval` can stay long (it is only the backstop).
`"ring": 0-100` in the JSON draws a small ring before the text, filled that far, in the text's colour (amber or red with the
state): how far a limit is used, say. A side taskbar, which has room for an icon or a few letters, leaves it out.

Instead of `command`, an add-on can name `file = %S/NAME/bar.json` (the same JSON, read again as soon as it
changes: its folder is watched; no file yet means just the icon, if any. `%S` is the folder programs keep their state in:
`$XDG_STATE_HOME`, else `~/.local/state`) or a fixed `text = 2FA` (or no text at all: the icon alone, a button for the add-on's window). Any of them can add:

```
icon = timer-symbolic                  # an icon theme name, drawn before the text in the text's colour
open = /usr/bin/yggdrasil-timer        # a click runs this (the add-on's own window) instead of opening the card
settings = /usr/bin/yggdrasil-weather-settings   # the card gets a Settings button that runs this
```

The JSON may name an `"icon"` (an icon name, replacing the conf's while it does) and carry `"until": UNIX-SECONDS`; `{countdown}` in its text is then drawn as the time left (m:ss or h:mm:ss) and
redrawn by the panel every second while it is to be seen, so a countdown needs no program running every second. Its pill has the
length of the widest digits and gets no shorter before that moment, so nothing beside it moves. A screen reader hears whole minutes.

A line can have rows of its own: `"more": [{"title", "value", "percent"}, ...]`, at most 24. It then has a chevron, and a click on it
opens the rows under it, each on one line with its meter in the middle; another click closes them. That is the panel's alone (nothing
is run), one line is open at a time, and a card opens with all of them closed. On a screen too low for the card the help sentence
goes first, then the last rows. The weather's rain by the hour is one.

A screen reader is told the whole card, so every button, row and field needs a `label`, `title` or `hint` that says what it is without
its icon. A field without a `hint` is only "Text".

An operating system that shows its updates with a `file` item can count them there: `"packages": N`, how many packages are
installed, updated or removed now, and `"done": M`, how many of them are, both whole numbers beside the other keys. A log-out,
restart or shutdown that waits for the update ([PANEL.md](PANEL.md), "A restart while programs are updated") then says
"61 of 290 complete." So does the login screen ([LOGIN_SCREEN.md](LOGIN_SCREEN.md)), when its own account may read the file.
Without `done`, without the file or with anything odd in it, they say only that programs are being updated: whether they are is
logind's word alone.

#### The Agents item (packages/agent-usage)

`agents.conf`, the agent-usage add-on's one item, is every AI agent on the computer and Claude's limits: the pill is Claude's
weekly usage and the time left until it resets, with a ring for the busiest limit (the number of agents running when no limit
is known). Its card's title says how many agents run ("Agents (3)"), and it has a tab for each AI service: Claude, Sarina, and
one more for every other service that has an agent here (Codex, say), so the row of tabs grows with the services. A tab lists
that service's agents that run now with their state (working or idle), usage and reset time where known, and when each last
did something; Claude's tab also has each of Claude's limits with its reset time and pace. Sarina has her tab while she is
installed, also when she does not run (it says so). With one service alone there are no tabs. An agent that does not run has no row: a conversation that is restarted leaves its old note behind each
time, and a list of those said nothing. It runs `yggdrasil-agent-usage --agents`, which reads Claude Code's own session notes,
its reading of Claude's limits and, when the assistant has one, `sarina fleet-status --json`; it watches the folders those come
from and is otherwise run every ten minutes. Nothing on it starts or stops an agent.

It also stands in for the Claude desktop app's tray icon (`tray = Claude_status_icon_*`, below): the app's icon, whose menu
said the same usage again, is left out of the tray, and its entries (Show App, Open Quick Entry, Quit) are buttons on
Claude's tab. While the app does not run that tab has one button of its own, Open Claude.

| | |
| --- | --- |
| ![The Agents item's card, Claude's tab, made-up agents](../assets/screenshots/agents.png) | ![The Agents item's card, Sarina's tab](../assets/screenshots/agents-sarina.png) |

#### The screen sharing item (packages/portal)

`screen-sharing.conf`, shipped with yggdrasil-portal, is a `file` item: the portal writes `screen-sharing.json` in
Yggdrasil's state folder (`~/.local/state/yggdrasil`, or where `XDG_STATE_HOME` says) whenever a program starts or stops sharing a screen on Yggdrasil's own compositor. While nothing is shared it is off; while
anything is, a red "Sharing" pill with the screen-shared icon, whose card lists each program (by its menu entry, else "A
program") with the screens it sees, and a Stop sharing button: its `act`, `yggdrasil-portal --stop-sharing`, has the running
portal end every share at once (each program is told its session closed).

It is a **sign**, something I must see for as long as it goes on. The signs are a fixed list in the code
(`packages/yggdrasil-conf/src/signs.rs`), known by the name of their integration file, so an add-on cannot make itself one.
What is different for a sign:

- It never goes behind the bar's arrow. Where there is almost no room it shows its picture without the word.
- A line in `bar-hidden` does not count for it, and Settings has no switch for it.
- The bar of a tiling screen, which has no other add-ons, has it at its right end.
- The panel draws its picture itself, whatever the icon pack, always in red, and says "Sharing" when the file has another text or
  none. Only `"state": "off"`, an empty file or none at all means that nothing is shared. Whatever else it says, the sign shows.

Integration files come from `/usr/share/yggdrasil/integrations` and `/etc/yggdrasil/integrations` alone, which are root's. There is
no folder of my own for them, so no program of mine can put a file in the sign's place. The file with the state is mine, though: a
program that runs as me and means harm can write "off" into it, as it could end the panel or have the next one start with
`YGGDRASIL_PANEL_ADDONS`, and one that copies the screen without asking the portal shows no sign at all.

The sign is on the bar, so it is not to be seen over a full-screen window, nor while an auto-hidden taskbar is away, and on a small
screen the open Fylgja lies over it.

#### Standing in for an app's tray icon (`tray`)

An add-on that shows what an app's tray icon shows can take the icon's place instead of sitting beside it:

```
tray = Claude_status_icon_*     # the icons' ids (StatusNotifierItem's Id): a whole id, or its beginning and `*`; at most 4
```

While the add-on shows (not switched off in Settings, not "off"), the panel leaves an icon with such an id out of the tray
and out of the list behind the bar's arrow, reads the icon's own menu, and puts its entries that can be pressed (not greyed
out, not separators or submenus; at most 6) as buttons at the top of the add-on's card. A press goes to the app as a choice
from its menu and closes the card. The menu is read when the icon appears and again each time the card opens. When the add-on
is switched off the icon is in the tray again. The buttons' ids (`tray:NUMBER`) are the panel's: an add-on's own JSON
cannot list one.

#### Cards you can use (`card` and `act`)

An add-on whose card has controls lists them in `"card"`, an array of blocks drawn in order (after `lines`, before `help`), and names
the program that handles a press in its conf:

```
act = /usr/bin/yggdrasil-timer press      # run as: act ID   (a field: act ID TEXT)
```

Blocks (every `id` is letters, digits and `._:+-`, at most 64; text is cut short):

| block | drawn as |
|---|---|
| `{"big": "{countdown}", "caption": "25 min timer", "progress": [FROM, TO]}` | a large clock-style line in a dark inner panel, a dim caption, a thin bar. `progress` is either two Unix times (the bar fills as time passes, redrawn every second) or one number 0-100 |
| `{"section": "PRESETS"}` | a small dim heading, with a thin rule above it unless it is the first block |
| `{"buttons": [{"id", "label", "icon", "accent", "close"}], "columns": 3}` | a grid of equal buttons (`columns` defaults to the number of buttons); `icon` is an icon name or path drawn before the label; `accent` fills it in the accent colour |
| `{"stepper": {"label": "Duration", "value": "25m", "minus": "ID", "plus": "ID"}}` | label, then − value + on the right |
| `{"field": {"id": "search", "hint": "Search accounts", "value": "", "submit": "ID"}}` | a text box. While the card is open, typing goes to it; each change runs `act ID TEXT` (the add-on answers with a new card), Enter presses `submit` |
| `{"list": [{"id", "title", "note", "value", "on", "close"}]}` | clickable rows: title and note on the left, value (bold) on the right; `on` marks the chosen row (a check) |
| `{"text": "...", "dim": true}` | a wrapped paragraph |

**A title and tabs.** `"title": "Agents (3)"` (top level) is the card's title in place of the add-on's name. `"tabs":
[{"label": "Claude", "lines": [...], "card": [...]}, ...]` (at most 8, each with a label) puts a row of tabs under the title:
the card shows the chosen tab's `lines` and `card`, then the add-on's own top-level ones, which every tab shares. A click on a
tab is the panel's alone (nothing is run, the add-on is not asked again), and the panel remembers the chosen tab for the next
time the card opens. `"tray": true` on a tab puts the entries of a tray icon the add-on stands in for on that tab (below).

`"close": true` on a button or row closes the card after the press (copying a code, say). After every press the panel reads the
add-on again at once (a `file` add-on writes its file; a `command` add-on is run again), so the card shows the new state. The panel
only ever runs `act` with an id that the card listed: what the add-on prints can choose among its own actions, never name a program.

`"refresh_at": UNIX-SECONDS` (top level) has the panel read the add-on again at that moment while its card is open (codes that roll
over, say). A `command` add-on with `interval = 0` runs only when its card opens and after presses, never in the background.

An add-on with a `card` opens its card from the pill; `open` is for an add-on that has no card.

### `apps` (an app launcher with per-app rules)

```
kind = apps
launch = /usr/bin/labyrinth-launch                 # + a desktop id; exits 0 when it started the app (dock, start menu, Settings)
unit_prefix = lapp_                                # its systemd units: PREFIXid.slice per app, PREFIXid_N.scope per run
settings = %h/.config/labyrinth/apps               # ID.json per app, read by the launcher: {"sandbox", "files": "all" | "folders",
                                                   #   "folders", "see_others"}; written by Settings > Apps
usage = %h/.local/share/labyrinth/app-usage.json   # {ID: {"launches", "last", "seconds"}}: "sort by usage"; optional
                                                   #   "net": {"2026-12-31": [received, sent]} in bytes: "sort by internet"
network = /usr/bin/labyrinth-appnet                # run with pkexec: `set ID allow|block|ethernet|wifi|ask`
                                                   #   optional: `viewers status --json` (no pkexec) prints {"on": bool, "apps": [ids]},
                                                   #   `viewers on|off` (pkexec): viewer apps start on "ask" (Security > Privacy)
network_rules = /etc/labyrinth/app-network.json    # {"rules": {UID: {ID: mode}}}, readable by the user
network_ask = /run/labyrinth/appnet-ask.sock       # {"op":"list"} and {"op":"forget","app","ip"}, one JSON line each way
```

Without one, or when it exits with anything but 0, an app starts by its desktop entry's own command. Without one, Settings > Apps
leaves out the network and sandbox sections. `%h` is the home folder.

### `branding`

```
kind = branding
accent = #7c54d6                   # the default accent until the user picks one
highlight = #ff8c32                # what is picked on a map (the time zone picker's chosen zone); default orange
wallpaper = /usr/share/wallpapers/labyrinth/labyrinth-purple.png
mark = /usr/share/example/logo/mark.svg   # the start button's logo; default the arrowhead of Labyrinth OS
```

`mark` is an SVG file. The panel draws its shape in the colour of the bar's text, so one drawing does for the dark and the light
style; a quiet, filled shape reads best, as it is about 15 pixels high.

The operating system's name and logo come from `/etc/os-release` (`NAME`, `LOGO`), not from here. `LOGO` names an icon. Settings >
General > About shows it in its own colors, but a logo of one color that would not be seen (a white one in the light style, a black
one in the dark style) is drawn in the color of the text, so one file does for both styles. A logo in a color that is seen, if not
strongly (a light green one in the light style), keeps it.

### `installer` (the live medium's installer)

```
kind = installer
command = /usr/bin/yggdrasil-install-system      # Yggdrasil's own install program, or the OS's
name = Labyrinth
cleanup = /usr/local/bin/labyrinth-install-cleanup
```

The window (`yggdrasil-installer`) runs `command`; the other keys (name, clean-up and finishing programs, `boot_loader =
systemd-boot` to start through systemd-boot instead of GRUB, boot menu theme, kernel options, the browser and optional-part
lists, `secure_boot = yes` to have Secure Boot set up) are in [INSTALLER.md](INSTALLER.md). An OS on systemd-boot keeps the
contract in [CONTRACTS.md](CONTRACTS.md), "systemd-boot installs".

### `report` (where Report a problem sends a report)

```
kind = report
name = Labyrinth OS                                       # whose support it is
email = support@artifextech.sh                            # where Email it sends the report
github = https://github.com/Artifex-Technologies/Labyrinth_OS   # optional: Open a GitHub issue, for someone with an account
include.a_selfcheck = Self-check | /usr/bin/labyrinth-selfcheck
include.b_packages = Packages | /usr/bin/pacman -Q
```

Settings > About > Report a problem makes one zip (`packages/report`): what the person wrote and chose (what it is about, recent
screenshots they tick), `device.txt` (make and model, board, firmware, processor, memory, each graphics card with its driver,
memory windows and PCIe link, the connected screens' makers, names and modes, disks, sound, the network devices' kinds and
states), the warnings of this start and the errors of the last one, the week's crashes, the session's own logs (the ends of the
state folder's `*.log`), and each `include.ID` command's output as `system/TITLE.txt`, in the IDs' order. Every
text is scrubbed first: the computer's name, the accounts' names and full names, saved networks' and paired Bluetooth devices'
names, the names of files in the person's own folders (Documents, Pictures ...: `<file>`), web links' paths (the site stays:
`https://drive-api.proton.me/…`), IPv4, IPv6 and hardware addresses, e-mail addresses and serial numbers become `<computer>`,
`<user>`, `<ip>` and the like; times are UTC (a clock's offset tells where someone is), the commands speak English, and a line
repeated in the journal is shown three times and then counted. A picture goes as it is. The zip goes to the Downloads folder.
Then: Email it opens the mail program with it attached (Thunderbird, Evolution, KMail, Geary and the like, through
`xdg-email --attach`) or, for webmail, a new message and the folder to attach it from; the address, a subject and a message (the
person's words, what it is about, the system) are there to copy into any mail service; and with `github`, Open a GitHub issue
opens the repository's new issue page with the subject and message filled in (an issue is public, under the person's
account, which the window says). Without this file the report is made all the same, for whoever helps the person.

![Report a problem, the report made](../assets/screenshots/settings-report-problem.png)

### `recovery` (undoing an update, going back to a restore point)

```
kind = recovery
undo_update = /usr/bin/labyrinth-rollback last-update     # puts the system back to right before its last update
rollback = /usr/bin/labyrinth-rollback     # optional: takes list, a restore point's number, undo
boot_menu = the two newest restore points from before an update (and the fresh install until there are two)   # optional
boot_menu_grub = every restore point (older ones might start read-only and without a desktop)   # optional
start_once = /usr/bin/labyrinth-start-once     # optional: takes list, set with a restore point's number, cancel
taken = labyrinth.taken     # optional: the word on an older version's kernel line that says when it was taken
```

Safe Mode's menu ([SAFE_MODE.md](SAFE_MODE.md)) offers **Undo the last update** when a file of this kind names `undo_update`: the
command is run with pkexec (an administrator's password, as for any change to the system) in the menu's terminal, so it can
say what it will do and ask before it does it. The menu says beforehand that this goes back to right before the last update of
the whole system and that what was installed since goes too, so that is what the command has to do. How the update is undone is
the operating system's business (a snapshot of the whole system, older packages); Yggdrasil only starts the command. What Agora's Update all installs after an
update has no snapshots of its own ([CONTRACTS.md](CONTRACTS.md)): it goes with that update. Without such a file the entry is not
in the menu.

Settings > Restore points uses the same file to say how to go back to a restore point, and names only what the file says the
system has; it runs none of these:

- With `undo_update`: Safe Mode's entry, by what it does (puts the system back to before the last update), never its program.
- With `rollback`: how to use that program in a terminal, as root through `run0`. The program (an absolute path, and its own
  arguments if it needs any) must take `list` (the restore points with Snapper's numbers), a restore point's number (that one
  becomes the system from the next restart on) and `undo` (reverses the last of those), as labyrinth-rollback does. The page
  names it by its file name when it is in /usr/bin, else by its whole path (`run0` looks a bare name up on the caller's PATH).
- With `boot_menu`, on a system that starts through systemd-boot (`/etc/kernel/cmdline` exists): to hold the space bar while
  the computer starts to try an older version from the boot menu, which offers what the key says (its words follow
  "It lists").
- With `boot_menu_grub`, on a system that starts through GRUB: to choose the older version in the boot menu, which offers what
  this key says. GRUB's menu has every snapshot (grub-btrfs), but one comes up with a desktop only where the operating system
  sees to it, so the words say which do not.

Without `rollback` the page says where Snapper keeps the restore points' files, to copy back by hand (with `undo_update`, for
any but the one from before the last update); with neither key, or without the file, it says it knows no way on this system
to put a whole restore point back.

**Restart into** (`start_once`) starts a restore point at the next start and only then, to look at it. It is a program (an absolute
path, with its own arguments if it needs any) that Settings runs with `pkexec`, and it takes these words. Give each word a polkit action
of its own (`org.freedesktop.policykit.exec.argv1`): `pkexec` takes the first action that fits the program, in no order, so one without
a word can ask for a password where `list` should not.

- `list` prints one line of JSON and never asks for a password, since Settings asks each time the page opens:
  `{"points":[41,38],"why":null,"chosen":null,"password":false}`. `points` are Snapper's numbers of the restore points that can be
  started so; the others have no button, and where there are both, a line under the list says so, with what the boot menu has (`boot_menu`, `boot_menu_grub`). `why` is a
  sentence when none can be right now, such as while the system is hibernated or when the boot menu's file is not one that the
  program may change; the page shows it in place of the buttons.
  `chosen` is the one the next start will start, if this program was told so. `password` is true when the older version may ask for
  the disk's password or its recovery key where the system itself does not; the question before the restart says it then.
- `set` and a restore point's number make it the one that the next start starts. This asks for an administrator. The start after that one
  has to be the normal system again, also when the older version was switched off hard.
- `cancel` takes that choice back, without a question also in a session that is not in front, and leaves one alone that another program made.

It ends with 0, or with another number and a sentence on standard error. Settings restarts the computer after the choice. When
that restart does not come about, also because I log out or shut down instead, the choice is taken back ([PANEL.md](PANEL.md), "A
restart while programs are updated"). A choice made without that restart stays for the next start, also after a shutdown, and the page
shows it with **Cancel**, also to somebody who may not see the restore points.

Right before that restart `list` is asked once more, without waiting long for it. When `chosen` is null by then, because packages were
changed and the restore point has left the boot menu, the computer is not restarted and a notification says why. An entry can be missing
only for a moment while the boot menu is written anew, so after a null the question comes once more, 5 seconds later, and that answer
counts. While the restart waits, Settings reads `list` again every 10 seconds if the page is open.

**In an older version** the panel says so after the sign-in, and Settings > Restore points says it in place of the list. Both are the
older version's own programs, so a restore point from before this version of Yggdrasil says nothing. An older version is a system whose
kernel line has `rootflags=` with a path that contains `/.snapshots/NUMBER/`, and whose `/` is an overlay (`systemd.volatile=overlay`
makes it one). `taken` names the word on that line that says when it was taken, as `WORD=2026-12-28T19:05:09Z` (UTC); without it, or
with anything else in it, the notice has no date.

### `settings-page` (an OS page in Settings)

```
kind = settings-page
title = Restore points
icon = document-revert
open = /usr/local/bin/labyrinth-restore --ui
```

A row in Settings' list that opens the OS's own window; Yggdrasil does not draw the OS's pages.

## Settings controls (any kind)

Any integration can add controls to its Settings page (Assistant for `assistant`, Security for `security`, otherwise a page named by
`name`). Each is one line; the value is `label | description | command`. The command is run with one more argument:

- `switch.ID = label | description | /path/cmd`: `status` prints `on` or `off`; `on` and `off` change it.
- `choice.ID = label | description | /path/cmd`: `list` prints one option per line; `get` prints the current one; `set OPTION` sets it.
- `action.ID = label | description | /path/cmd`: run as is when the button is pressed (output, if any, is shown).

Controls appear in the order of their IDs. A command that fails or is missing hides its control; Settings never guesses.

## What stays out of integrations

Anything every system needs is Yggdrasil's own: media keys, screen keys, user accounts, power limits, printers, the app launcher.
Proton Drive in Minos is Minos's own feature too (an rclone mount; its user unit ships with Minos and runs only once you connect).
Minos reads a folder on it, or on any FUSE or network drive, in the background: while the drive is slow to answer the tab says
"Waiting for the drive to respond" and the window keeps working, and the disk list asks only the computer's own disks for their size.
What else it asks of such a drive (a file's details, a rename, the trash) runs in the background too.
Those helpers live in Yggdrasil under `yggdrasil-*` names.

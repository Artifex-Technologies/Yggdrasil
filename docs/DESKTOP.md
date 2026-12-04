# Desktops (2026-10-11): two modes, chosen at login (history)

**Status 2026-11-29: this page is a record of how Labyrinth's desktop was put together on 2026-10-11, before Yggdrasil.**
KDE is gone: it was removed from the owner's PC on 2026-10-24 and from the code on 2026-10-26. Today there is one desktop,
Yggdrasil on its own compositor (`packages/compositor`; the session's start is in `packages/session`), with Yggdrasil's own
top bar, dock, lock screen and login screen. Until 2026-11-29 it ran as a session on Hyprland 0.57, which is gone from the
code too. Windows float by default; screens set to tile in Settings > Displays tile them Omarchy-style, which the compositor
does itself instead of Krohnkite. Plasma, the KWin scripts, Krohnkite, Klassy, the WhiteSur themes and
`labyrinth-plasma-setup` named below are no longer used. The shortcuts in use today are in [SHORTCUTS.md](SHORTCUTS.md).

As it was on 2026-10-11: Labyrinth shipped two desktops and you picked one at the login screen. Both share the same apps,
files, Minos, installer, snapshots and settings.

| | macOS-style (default) | Tiling (Omarchy-style) |
| --- | --- | --- |
| Session | KDE Plasma (Wayland); gone since 2026-10-24 | Hyprland |
| Look | WhiteSur (macOS Big Sur), the look of SmallSur: traffic-light-style buttons on the right in Windows order (minimize, maximize, close), Apple-style menu bar, floating dock | Dark green, blurred translucent windows, Waybar |
| Windows | Float; snap to edges; Meta + T opens KDE's tiler | Float by default too (macOS-like rules), SUPER + T tiles one |
| Menus | The focused app's File/Edit/View in the top bar (global menu) | None (apps keep their own) |
| Terminal | Ghostty (Win + Return): tabs in the title bar; F12 drop-down with tabs | foot (SUPER + Return) |
| Launcher | Tap Meta (Kickoff), or Alt + F1 | SUPER + Space (fuzzel) |
| Dock | Floating, always visible like the Windows taskbar: maximized and new windows stop above it. A password box (authentication, Bluetooth pairing, a network password) has its own lock icon there and blinks in the highlight orange (the time zone map's) until it is answered | None (as in Omarchy) |
| Full screen | Meta + F (or F11 in the app) covers the dock and top bar; Meta + Space brings them up over the app, Esc puts them away | SUPER + F |
| Lock screen | Plasma's | hyprlock, the "Split" design from omarchy-lock-explorer |

Switch: `labyrinth-switch-mode macos|tiling` (also in the launcher as "Switch to Tiling Desktop" and in
the Hyprland power menu). It sets what the login screen starts on and logs you out.

## One screen macOS-style, one screen Omarchy-style (2026-10-11)

Inside the macOS-style desktop, one monitor could work like Omarchy while the others stayed
Windows/macOS-like (today Yggdrasil's compositor makes the same split itself, from
`~/.config/yggdrasil/tiling`). It was one Plasma session, so the clipboard, drag and drop and moving windows
between screens all work. On this machine the LG DualUp is that screen (`"tiling": true` in
`displays.json`; labyrinth-displays turned it on once per port; both removed 2026-11-11, nothing ran them any more). By hand: `labyrinth-tiling HDMI-A-1`,
`labyrinth-tiling off`, `labyrinth-tiling` (show).

| | Everyday screens | Tiling screen |
| --- | --- | --- |
| Windows | Float; new ones fit above the dock | Tiled by Krohnkite (`kwin-scripts-krohnkite`), 8 px gaps, no title bars |
| Bar | Top bar + dock | Slim bar: workspaces left, clock centre, no dock |
| Workspaces | One | Its own 1-9 (Plasma 6.7 per-screen virtual desktops) |
| Win + Arrows | Snap, maximize, restore/minimize | Move focus |
| Win + Shift + Arrows | Window to the other monitor | Swap tiles |
| Win + 1..9 / Shift | Dock app N | Workspace N / send window there |
| Win + W | Overview | Close window |
| Win + Space | Dock and top bar over full screen | Launcher (KRunner) |
| Win + T | Plasma's tile editor | Float or tile the window |
| Win + - / = (Shift) | Zoom out / in | Shrink / grow tile width (height) |
| Same everywhere | Win + Return terminal, Win + F full screen, Win + Shift + Alt + Left/Right window to the other monitor, Win + E/R/I/L/V | |

How: the KWin script `labyrinth-screen-keys` owns these keys and calls the Windows-style action or
the Krohnkite one depending on the screen of the focused window (the built-ins they replace are
unbound in `kglobalshortcutsrc` and called by name). `labyrinth-tiling` writes Krohnkite's settings
(`ignoreScreen` = every other connector), enables per-screen desktops and adds the slim bar.
Verified in a VM with two monitors (shaped like the Acer and the DualUp, at half size).

## Window title bars (2026-10-11)

Goal: like Vivaldi and Spotify on Windows, or GNOME's header bars, the window buttons share the top
row with the app's own controls, and there is no grey title bar or chin wasting space.

- **Apps that draw their own title bar** (client-side decorations): Minos (its top strip is the
  title bar: menu, theme, status, drag area and traffic lights; `packages/minos/src/chrome.rs`), GTK
  and libadwaita (GNOME) apps, Chromium/Electron apps with their native-frame option off (Vivaldi:
  Settings > Appearance > "Use native window decoration" off; VS Code and Obsidian default to their
  own frame), Firefox, Steam, Spotify. Plasma draws nothing around them.
- **Terminal:** Ghostty replaced Konsole and Yakuake (2026-10-11): it draws its own title bar with
  the tabs in it (`gtk-titlebar-style = tabs`), traffic-light buttons from
  `~/.config/ghostty/labyrinth.css`, and F12 opens its drop-down "quick terminal" (with tabs). Konsole
  could not put its toolbar beside the window buttons. A Labyrinth terminal of our own may replace
  Ghostty later.
- **KDE/Qt apps** (under KDE; Klassy is not installed now: for a window that asks for server-side decoration Yggdrasil's
  compositor draws a grip and three round buttons in its top right corner and no title bar,
  see [COMPOSITOR.md](COMPOSITOR.md)) could not draw their own, so the title bar was Klassy (`klassy`, our PKGBUILD) set up
  by `labyrinth-plasma-setup` from `usr/share/labyrinth/klassy/klassyrc` (generated by
  `scripts/gen-klassyrc.py`): macOS traffic lights (exact colours, symbol on hover) on the right in
  Windows order, title bar in the app's own colour so it and the toolbar read as one header, no
  border or chin (BorderSize None) with invisible resize edges just outside the window, soft shadow.
  The app style is Kvantum's WhiteSurDark (dark toolbars to match).
- Verified in the VM: Konsole's title bar and toolbar are the same colour (#363636), no chin, resizing
  from the right, bottom and left edges works. WhiteSur's own aurorae decoration was dropped: it draws
  a grey border and a 12 px strip under every window and has no invisible resize edges.

How the macOS mode was put together (KDE era; none of this is used now):
- Packages: `plasma-desktop` etc. from Arch, and our `whitesur-*` packages (`packages/pkgbuilds/whitesur-*`,
  built from vinceliuice's WhiteSur projects, GPL-3, pinned to a commit with a checksum).
- First login: `labyrinth-plasma-setup` applies the WhiteSur-dark look and runs
  `usr/share/labyrinth/plasma/layout.js`, which builds the top bar (launcher, desktops, app menu,
  tray, clock, power) and the floating dock. Delete `~/.config/labyrinth/plasma-setup-done` to redo it.
- Monitors: `labyrinth-displays --kde` gives each new monitor its best mode (the largest resolution
  that runs at 60 Hz or more, at its highest refresh rate), once per monitor.
- Windows never sit under the dock: KWin reserves its space for maximized windows, and the KWin
  script `labyrinth-fit-windows` (`usr/share/kwin/scripts/`) shrinks a window that opens or grows
  taller than the free area. Full-screen windows are exempt. The Hyprland session lost that rule
  until 2026-11-08 (a window back from maximize took its old size, under the dock) and then had it
  as a keep-clear block in its Lua configuration. Yggdrasil's compositor has the same rules itself
  (`packages/compositor/src/placement.rs`): a floating window is moved out from under the bar and
  the dock, and shortened if it does not fit. That happens when the window opens, when it comes
  back from maximize or full screen, and when the room the bar and the dock leave free changes
  (the dock appears on a screen). An X11 window that covers its whole screen exactly (a borderless game
  or a video: such a window places itself) and true full screen are left alone; the compositor's journal names
  an X11 window it leaves over the bar that way, once. A Wayland window never chooses its place, so one at the
  whole screen's size only opened before there was a bar, and it is moved clear when the bar appears
  (since 2026-11-30). No floating window opens bigger than its screen
  (in the Hyprland session since 2026-11-13): on my laptop (a small screen at scale 1.5 or 2) VS
  Code's workspace-trust dialog opened larger than the screen and I had to drag it around to read
  it. A window that opens bigger than the room the bar and the dock leave free is made as big as
  that room less the 8-pixel gap and centred in it; one that fits keeps its size. Kept window
  places are fitted the same way (sizes kept before a scale change were too big), and a dialog or a
  second window of a program that has one open is not kept as a place of its own
  (`packages/compositor/src/places.rs`). Tested on rectangles in `placement.rs` and on a headless
  compositor (`packages/compositor/tests/behaviour.rs`,
  `windows_keep_clear_of_a_dock_that_appears_and_come_back_from_maximize_at_a_normal_size`;
  `packages/compositor/tests/places.rs`).
- Verified in a VM: the desktop, the dock, the window buttons, the global menu in the top bar, the
  Meta-key launcher, the installer, maximize stopping at the dock, full screen and Meta + Alt + P
  (now also Meta + Space) raising the panels over it. Not yet verified: NVIDIA, the real monitors.

# Desktop (history: the Hyprland design notes)

The dock described below was removed from the tiling desktop on 2026-10-11.

Goal: a macOS-like desktop, left-side window buttons, a dock and blur like COSMIC's,
and a top bar like the Omacosy one (workspaces, Spotify, weather, network, volume,
clock, quick settings with power options).

## Decision: Hyprland as the desktop, COSMIC as a second session

| Wanted | COSMIC (cosmic-comp) | Hyprland + Waybar + dock |
| --- | --- | --- |
| Window blur | Merged to `master` 2026-07-09 ([PR #2179](https://github.com/pop-os/cosmic-comp/pull/2179)) but **opt-in per app** (`ext-background-effect-v1`); the PR says COSMIC's own apps do not use it yet and few others do. Release not stated. Reports of glitches on some AMD setups | Compositor blur on any translucent window, today |
| Buttons on the left | No setting found in a search (I could not confirm one exists) | GTK apps: `gtk-decoration-layout` (done, below). Others: needs the `hyprbars` plugin (not done) |
| Top bar with Spotify, weather | Applet list I found (cosmic-applets 1.0.3): app list, audio, battery, bluetooth, input sources, minimize, network, notifications, power, status area, tiling, time, workspaces. **No weather or media applet listed**; the audio applet has MPRIS support. Custom applets are possible in libcosmic (Rust) | Waybar has `mpris`, `network`, `bluetooth`, `pulseaudio`, `clock`, workspaces, and custom modules for the rest |
| Dock | Built in | `nwg-dock-hyprland`, styled after COSMIC's |

So the look you described is easiest and most complete on Hyprland. COSMIC stays
installed (`cosmic-session`) and appears as another session at the login screen, so
you keep the desktop you like and can compare. Making COSMIC itself match (a Rust
applet for weather and Spotify, blur once apps adopt it) is possible later.

**Omacosy** is macOS-only (a Swift bar, AeroSpace, Karabiner, launchd); none of its
code can run here. Its **layout** is what we copy; its bar items map to Waybar modules.

## What was built

All under `profile/airootfs/home/live/.config/` (copied into new users' `/etc/skel` by
`labyrinth-install-cleanup`) plus `/usr/local/bin`. This tiling desktop was removed on 2026-11-05 (Labyrinth OS commit
`bcafed8`): its configs, Waybar, mako, fuzzel, foot and the helper scripts below are gone, and Yggdrasil has its own bar,
notifications, launcher and lock screen. Only the GTK settings and the weather remain.

| Piece | File | State |
| --- | --- | --- |
| Session, keybindings (Omarchy's), NVIDIA env | `hypr/hyprland.lua`, `hypr/bindings/tiling.lua` | Removed 2026-11-05 (was adapted from Chymaera's, now LykanOS's, boot-tested Lua config) |
| Look: rounding 12, shadows, blur, gaps 6/12 | `hypr/looks/labyrinth.lua` | Removed 2026-11-05 |
| Top bar | `waybar/config.jsonc`, `style.css` | Removed 2026-11-05 (never rendered) |
| Dock | `nwg-dock-hyprland/style.css`, started by `labyrinth-shell` | Removed 2026-11-05 with `labyrinth-shell` (never rendered) |
| Spotify controls | bar modules + `playerctl -p spotify` | Removed 2026-11-05 with the bar (never run) |
| Weather (optional component) | `packages/yggdrasil-weather` (Rust) | **Tested**, and run live against the real services. See [WEATHER.md](WEATHER.md) |
| Power / quick settings | `labyrinth-quick-settings` (fuzzel menu) | Removed 2026-11-05 (it was tested with a stand-in menu and systemctl) |
| Left-side buttons (GTK apps) | `gtk-3.0/settings.ini`, `gtk-4.0/settings.ini` | Standard GTK setting; not seen on screen |
| Translucent terminal | `foot/foot.ini` | Removed 2026-11-05 |

Tests: Labyrinth OS's `tests/test_desktop_scripts.sh` now has 2 checks (the GTK buttons' order, and that none of the removed
desktop's configs is left); `tests/test_bar_tools.py` went with the bar on 2026-11-05.

## What we took from Omacosy

Omacosy ([MIT](https://github.com/paulsp94/omacosy)) is a macOS desktop, so these are its
*ideas*, rewritten for Linux; none of its code is used.

| Omacosy | Labyrinth | State |
| --- | --- | --- |
| Bar: workspaces, active app, Spotify, weather, network, volume, clock | Waybar modules, same order | Removed 2026-11-05 with Waybar (never rendered) |
| Floats pill (shown only when the workspace has floating windows) | `labyrinth-floats` | Removed 2026-11-11 (Waybar, which showed it, went on 2026-11-05; Yggdrasil's own panel replaced it) |
| Activity pill opens a floating btop | `custom/activity` + a float rule for `labyrinth-activity` | Removed 2026-11-05 with Waybar (never run) |
| `Super+K` keybinding cheat sheet | `labyrinth-keys` (reads `hyprctl binds -j`) | Removed 2026-11-05 (it was tested with a fake `hyprctl`) |
| Caps Lock as the Super key | Not enabled. In Hyprland it was one input option (`kb_options = "caps:super"`) in `hyprland.lua` | Not done |
| Workspace overview with live previews and search | Would have needed a Hyprland plugin (hyprexpo); its Lua configuration was unverified | Not done |
| Focus follows mouse, focus ring | `follow_mouse = 1` and a thin border already set | Done |
| Trackpad swipes, per-monitor workspace slots | Not applicable (desktop, one monitor assumed) | Skipped |
| Theme system (one 22-color palette driving everything) | Colors are hard-coded in the CSS/Lua today | Not done; the Omarchy theme system is the likely route |
| Bar popups and sliders (volume, brightness) | Clicks open pavucontrol and friends | Not done |
| Clean uninstall manifest | Not needed: Labyrinth is the OS, not an overlay | Skipped |

## Your two displays

Read from Windows on 2026-10-10 (read-only):

| | Display 1 (primary) | Display 2 |
| --- | --- | --- |
| Model (EDID) | Acer Predator X34 GS | LG DualUp (reported as "LG SDQHD") |
| Shape | 3440x1440 ultrawide, 144 Hz (Windows showed 143 Hz) | Tall 2560x2880 (8:9), 60 Hz |
| Windows scaling | 100% | 125% (shown as 2048x2304) |
| Position | 0,0 | Right of display 1, top edge 783 px above display 1's top |

Removed 2026-11-11 (nothing ran it any more; kept here as the record of the layout): `labyrinth-displays` turned that into Hyprland's documented
`hl.monitor({ output, mode, position, scale })` calls and saves them in
`~/.config/hypr/monitors.lua`, which `hyprland.lua` loads in a protected call. Rules in
`/usr/share/labyrinth/displays.json` match on the monitor's model, **not** its port name
(Hyprland's names such as `DP-1` depend on which port each cable is in, which is unknown
until the machine runs). So swapping ports does not break the layout. 125% of
2560x2880 divides to whole pixels (2048x2304), so no rounding. A monitor it does not
recognize is left to Hyprland (preferred mode, automatic position).

**Tested:** the planning logic, with fixtures shaped like `hyprctl monitors all -j`
(13 checks): your layout, either order, other ports, unknown monitors, missing modes,
write-once-and-reload. **Not tested, because it needs the real machine:**

- Whether Hyprland's real description/model strings contain "X34 GS" and "SDQHD". If not,
  nothing breaks (both fall back to automatic) but the layout is not applied; run
  `labyrinth-displays --list` and fix the `match` text.
- Whether Linux offers the DualUp's 2560x2880 mode. One retailer review says it needed
  fiddling; that is anecdotal. The rule asks for that exact mode and falls back to
  preferred. A forced mode may be needed.
- Whether the 144 Hz mode and G-Sync Compatible (variable refresh) work with the NVIDIA
  driver on Wayland. VRR is **left off**; I found no source either way.
- **Apps running through XWayland** (Steam, most Proton games) can look blurry on the
  125% display. Not addressed.
- **Settings > Displays** works like Windows 11's (2026-11-13). With two or more displays attached (a disconnected one
  counts), a box at the top shows each display to scale, numbered by connector (1, 2, 3). Drag one to arrange them: it lands
  edge to edge with the others, lined up when it is near, and a display left apart moves back in. The places are written to
  `~/.config/yggdrasil/monitors.lua` when it is let go, with the main display at 0,0. Click a display to select it (accent
  colour); only its settings show below:
  - resolution, refresh rate and scale;
  - orientation;
  - "Make this my main display";
  - the tiling switch;
  - **Display mode**: Extend (the default) or Disconnect (`disabled = true` in monitors.lua).

  A disconnected display stays in the box, smaller and grey, with Connect among its settings. The last display showing the
  desktop cannot be disconnected. A change of resolution, refresh rate, orientation or mode asks "Keep these
  display settings?" and is put back after 15 s unless kept. A thread of Settings' own waits for the answer, so the change is
  put back even when Settings is on the screen that went black. **Identify** has the panel show each display's number large
  in its middle for 3 s. With one display there is no box: its settings show at once, without Disconnect. HDR
  is not offered. Duplicate (a copy of another display) and a variable refresh rate per display are not offered either: the
  compositor reads no `mirror` or `vrr` from monitors.lua. Dragging is unit-tested (the snapping, the joining up, the main
  display at 0,0). The box was checked in screenshots and by clicking, not yet by dragging on a real screen.
- The top bar is on every monitor; the dock only on the **main display** (2026-11-13). That is the monitor at the top left
  until another is chosen in Settings > Displays ("Make main"), saved in `~/.config/yggdrasil/display.conf` by its make and
  model (the port only decides between two alike), so it stays main on another port; when it is unplugged the top-left one
  takes over. Notifications, the on-screen volume and the menus opened by a key follow it, and Yggdrasil's own compositor
  makes it X11's primary monitor. The panel watches the settings folder (inotify) and the screens (Wayland events), so the
  dock moves at once. The login screen shows its sign-in on the same display (the panel hands the choice over; see
  [LOGIN_SCREEN.md](LOGIN_SCREEN.md)).
- An app installed or removed shows in the start menu, search and the dock at once, and so does a new or replaced icon: the
  panel watches the app folders (every XDG data folder's `applications`, Flatpak's exports, `~/.local/share/applications`)
  and the folders of the icon packs in use (inotify, 2026-11-13), and takes up a package's burst of files once it has been
  quiet for 0.5 s. Folders that are not there yet (Flatpak before its first app) are waited for. Past the inotify watch
  limit the panel says so once in its log and looks every 4 s instead, as it used to.
- The panel is idle when nothing happens (2026-11-13): no timer ticks, no program is started, nothing is looked at. Its short
  timers run only during what they are for (a held key, the dock's peek over a full-screen window, a drag to the notch, the
  dock's window list) and are dropped when it ends; the clock wakes on the minute (every second only while seconds show); the
  desktops, network and Bluetooth are read again when the compositor or NetworkManager and BlueZ signal a change; the add-ons,
  the volume and the brightness wait for theirs. Measured headless (our compositor `--headless`, a private D-Bus, voluntary
  context switches from /proc): the event loop woke 2255 times a minute before and 4 after; all its threads 3345 before and
  about 200 after (about 100 with the screen-reader support off). `the_panel_ticks_only_while_something_goes_on`
  (packages/compositor/tests/apps.rs) holds it there. What still wakes it (known limitations):
  - **The `blocking` crate's thread pool** (through zbus): its release 1.7.0 keeps an idle pool thread for good and wakes it
    twice a second, and AccessKit's (the screen-reader support) D-Bus connection starts one: 120 wake-ups a minute. Every
    package's lock file holds blocking at 1.6.2, whose idle threads end after half a second (checked in CI), until a release
    after 1.7.0 has the fix (upstream issue 83). Measured headless over a minute with an accessibility bus: 130 wake-ups with
    1.7.0, 9 with 1.6.2; 14 with a screen reader on.
  - **Heimdall's alerts** were asked for every 5 s over its local API (24-30 wake-ups a minute). Since 2026-11-30 the panel
    waits on Heimdall's `GET /v1/alerts/wait` instead, which answers when an alert is raised: one request a minute while
    nothing happens. A Heimdall from before that is asked every 5 s as before.
  - Night Light (yggdrasil-conf, shared with Settings) sleeps until the clock next changes the light (a turn-on or turn-off,
    each minute of a fade, the end of a hand switch, at most an hour ahead) on a wall-clock timer, or until the other program
    writes its files or the time zone changes (inotify); without a schedule it does not wake at all. Until 2026-12-01 it
    looked once a minute.
- Which monitor games use when fullscreen, and workspace assignment per monitor.

## Optional software

Spotify, Obsidian, Steam, Proton Drive, Proton Pass and the rest are optional
*components*, not part of every install; see Labyrinth's [COMPONENTS.md](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/COMPONENTS.md).
While one is not installed, nothing of it shows anywhere in the desktop: no greyed-out row or button
([INTEGRATIONS.md](INTEGRATIONS.md), "A program that is not installed leaves no trace").

## Quick settings and hibernate

The power button opens a menu: Settings, Sleep, Hibernate, Log out, Restart, Power
off. Log out, Restart and Power off ask to confirm. Settings opens Network, Sound,
Bluetooth, Displays, Gaming check.

**Hibernate is only listed when it can work**: the kernel supports it, a real (non-zram)
swap at least as big as RAM exists, and `resume=` is on the kernel command line. The
installer currently uses zram only, so today Hibernate does **not** appear. To get it,
the install needs a swap file or partition of about 64 GB (~6% of the 1 TB disk) plus
resume configuration. That is a decision for you; see the end of this file.

## The Windows-style layout: the taskbar (2026-12-02, YGG-20) and the notification centre (2026-12-04)

A second arrangement beside the macOS-style top bar and dock. **Choosing it**: Settings > Appearance > Layout, a card with a
small picture of each layout, or the installer's Appearance page for the new account (docs/INSTALLER.md); macOS-style is the
default. Settings then has a **Taskbar** page in the place of Top bar and dock (never both): Position (Bottom, Left, Right,
Top), Alignment (Left or Centre on a bottom or top taskbar, Top or Centre on a side one), Lock the taskbar, Auto-hide and its
background; the taskbar's own menu opens it (Taskbar settings). The choices are kept in `~/.config/yggdrasil/panel.conf`
(yggdrasil-conf): `layout = macos | windows`, `taskbar_edge = bottom | left | right | top`, `taskbar_align = start | center`,
`taskbar_locked` (yes by default) and `taskbar_autohide` (no by default), and the panel follows the file as it is written, so a
choice in Settings changes the desktop at once. In the Windows-style layout there is no top bar
and no dock: one taskbar along an edge of the main display (`packages/panel/src/taskbar.rs`), in Yggdrasil's look (the dock's
colour and opacity, rounded buttons, the accent), 48 px tall at the bottom or top and 64 px wide on a side, bigger with the text
size.

- **What it holds.** The start button and the apps (the dock's: pinned first, then the running ones), at its start or in its
  middle; at the far end the bar add-ons, the tray's icons (the ones with no room and the hidden ones behind a chevron), the
  status button (the network's and the sound's icons, and a laptop's battery) and the date and time button: the time and the
  date in two lines (the short date on a side) and a bell with the count of unread notifications on it (a moon in its place
  while Do not disturb is on). The focused app has a lit button and a long accent line on the
  side toward the screen's edge, a running one a short line. Clicks are the dock's: focus, minimize, the next window; resting on
  an app lists its windows; a right click opens its menu ("Pin to taskbar" or "Unpin from taskbar"); a pinned app is dragged
  along the taskbar to another place. The date and time button opens the notification centre.
- **Beside it, on any edge.** The start menu, an app's menu and window list, the add-ons' cards, the tray's menus, quick
  settings and the notification centre open beside the taskbar at the button they came from (`taskbar::Hang`), kept on the screen; the start menu of a
  centred taskbar in the middle, as Windows 11's.
- **In front of every window**, and it reserves its thickness: a maximized window stops at it. Over a full-screen window it steps
  aside, as the bar and the dock do.
- **Its menu**: a right click on its empty part: Task Manager (only when it is installed), Taskbar settings (opens
  Settings > Appearance > Taskbar), the edges Left, Top, Right and Bottom (each with a picture of that edge, the current one
  ticked) and Lock the taskbar (ticked while locked), in the panel's menu look. **Locked** (the default) the taskbar is not
  moved at all: the menu has no edges and a drag does nothing. **Unlocked**, the menu's edges move it, and so does pressing its
  empty part and dragging toward another edge: the drop preview (its outline in the accent) shows on the edge the pointer points
  at (the screen cut along its diagonals, as Windows decides), and on release the taskbar moves there. The edge and the lock are
  written to panel.conf.
- **Auto-hide** (`taskbar_autohide`): the taskbar reserves nothing (windows fill the screen) and stays away; a strip one pixel
  thick along its edge takes the pointer arriving there and brings it out over the windows. It goes 0.4 s after the pointer has
  left its reach (its thickness and 24 px), and a menu or card it opened keeps it out; the start menu or the notification centre opened
  by a key brings it out with them. This is the dock's way back over a full-screen window (`check_dock_peek` in the panel, the same
  code): the pointer is looked at, every 100 ms through the compositor, only while the taskbar is out. While it is away nothing
  ticks: the strip waits for the pointer.
- **Quick settings** (`packages/panel/src/quick.rs`): a click anywhere on the status button opens it beside the taskbar, and so
  does Super+A (as Win+A; `yggdrasil-panelctl quick-settings`, the panel's `ToggleQuickSettings` on D-Bus), which closes it
  again; in the macOS-style layout Super+A opens Fylgja on its Controls section, that layout's quick settings. A
  right click on its battery opens the battery's card instead (the power mode and the charge limit, as the top bar's battery
  pill has them). Over it, while something plays, the card of what is playing (cover, title, artist, previous, play or pause,
  next). In it the tiles, six to a page and more behind the dots at the right (the wheel turns them too): Wi-Fi and Bluetooth
  (a click switches them, the arrow opens their page; the Wi-Fi tile is named after the network joined), Airplane mode (every
  radio, as the airplane key does), Accessibility (Settings > Accessibility), Energy saver (power-profiles-daemon's power
  saver), Night light and Dark mode; then the brightness (a laptop's own screen) and the volume (its speaker mutes, its arrow
  opens the Sound output page), and at its foot the battery's level and a gear for Settings. Anything this computer does not
  have is left out, never greyed out: no Wi-Fi or Bluetooth adapter, no radio switch, no power profiles, no backlight, no sound
  server, no battery. **Wi-Fi page**: the switch, the networks in reach (strength, a lock on a secured one, the one joined
  first); a click joins a network joined before at once and opens Settings to join any other (its password, its sign-in page);
  More Wi-Fi settings and a fresh look for networks. **Bluetooth page**: the switch, the paired devices (a click connects or
  disconnects one), Add a new device and More Bluetooth settings. **Sound output page**: the outputs (a click makes one the one in
  use), the volume mixer (each app that plays, with its own volume) and More volume settings. Each page has a back arrow;
  Escape closes it. It reads Fylgja's Controls (the same readings, every second while it is open) and the brightness, the
  radios, the power profile, and the networks or the devices while their page shows; nothing is read while it is closed. The
  status button's sound icon follows the volume as the volume pop-up hears it change, without looking.
- **The notification centre** (`packages/panel/src/centre.rs`): the date and time button opens it beside the taskbar as quick
  settings opens (above a bottom taskbar, beside a side one, below a top one); so do Super+N (as Win+N) and the panel's
  `ToggleCalendar` on D-Bus. A second click, Escape or a click elsewhere closes it. Two cards, in Windows 11's arrangement:
  - **Notifications**: the title, with Do not disturb (the moon) and Clear all on its right; Clear all only while there is
    something to clear. While Do not disturb is on, a note says so (with the time a Focus ends), or that the quiet hours are on
    and until when, with a link to Settings > Appearance > Notifications. Then the notifications grouped by app, the app with
    the newest first: each group shows its newest, and "+4 notifications" opens it out ("Show fewer" folds it again). A click
    on a notification opens it as a click on its pop-up does; pointed at, an x puts it away, and the x beside the app's name
    clears all of that app's. The wheel scrolls a long list. They are the same notifications as Fylgja's list and the
    right-hand pane (`notify.rs`): what is cleared, Do not disturb and an opened group are theirs too, and the centre open
    marks them read (the bell's count goes).
  - **Calendar**: today's date (a click goes back to this month) with a caret that folds the month away and back, and the
    month with arrows to the one before and after (the wheel over it turns it too). At its foot **Focus**: minus, the minutes
    (5 to 240, 30 at first), plus and a Focus button. Focus is Do not disturb for that many minutes: it is on at once, the foot
    counts the minutes left and offers End focus, and when the time is up Do not disturb goes off by itself, also with the
    centre closed. The end is kept in panel.conf (`notify_dnd_until`, beside `notify_dnd`; 0 when Do not disturb was turned
    on by hand), so a Focus outlasts a restart of the panel, and one whose time ran out while the panel was not running ends
    when it starts. Do not disturb switched by hand (here, in Fylgja's list or in Settings) ends a running Focus; turned on by
    hand it stays on until it is turned off. The month folded away and the minutes chosen are kept while the panel runs.
  - Light: nothing in it is timed while it is closed. The panel already wakes once a minute for the clock; Focus has no timer
    of its own: that wake-up is set for whichever comes first, the next minute or Focus's end, and while the centre is open,
    the next minute of its countdown (no seconds are shown, so nothing ticks every second).
- **Screen readers**: the taskbar is a tool bar, "Taskbar", with the buttons the bar and the dock have (the start menu, each app
  and its state, the add-ons, the tray, the clock); an open menu (the taskbar's, an app's, a tray icon's) is a menu of its
  entries, the edges radio buttons with the current one checked and "Lock the taskbar" a check box with its state, each a reader
  can choose. The date and time button reads the time, the date and the unread count (and "Do not disturb on"); the
  notification centre is a dialog, "Notification centre", whose buttons all have names: each notification by its app and title,
  a group's "+N notifications" or "show fewer", Do not disturb with its state, Notification settings, the month's arrows, the
  minutes, "Focus for 30 minutes" and "End focus, 24 min left". Quick settings is a dialog, "Quick settings": each tile named
  with its state ("Wi-Fi, on, connected to" the network, "Bluetooth, off", "Night light, on"), each arrow where it leads ("Wi-Fi
  networks", "Sound output"), the dots "Tiles, page 1 of 2, shown", the media buttons with what plays, and the brightness and
  the volumes as sliders with their level ("Volume, 64%"), which a reader sets (AT-SPI's value) or steps by 5 %, never by a
  click; on a page behind, "Back", the switch, each network ("Library Guest, open, signal 64%", "joined before"), each device
  ("connected" or "paired"), each output and the links to Settings.

![The taskbar's menu](../assets/screenshots/taskbar-menu.png)

![The taskbar on the left with the start menu](../assets/screenshots/taskbar-left-start.png)

![Quick settings](../assets/screenshots/quick-settings.png)

![Quick settings' Wi-Fi page](../assets/screenshots/quick-settings-wifi.png)

![The notification centre over a bottom taskbar, Do not disturb on](../assets/screenshots/notification-centre.png)

![The notification centre beside a left taskbar, a Focus running](../assets/screenshots/notification-centre-left-focus.png)

![Settings > Appearance > Taskbar, with the taskbar at the bottom](../assets/screenshots/settings-appearance-taskbar-windows.png)

The pictures' notifications, Wi-Fi, Bluetooth, sound and what plays are made up (`tests/screenshots/panel-fixture.json`, read by a debug build
of the panel named in `YGGDRASIL_PANEL_FIXTURE`; a release build never reads it).

Tested: `packages/panel/src/taskbar.rs` (the edge a drag points at, where the cards go on each edge, where the apps go, the menu
locked and unlocked), `a11y.rs` (the taskbar and its menu, the notification centre and quick settings with its sliders' steps,
for a reader), Settings (`layout_tests`: the Dock and Top bar or the Taskbar page by the layout, the alignment's words by the
edge, the clicks and what they write; `appearance:taskbar`), the installer (the Layout in the plan) and
yggdrasil-install-system (the account's panel.conf written for Windows-style, none for macOS-style, an unknown layout refused),
the compositor's table (Win+A), `tests/a11y/panel_a11y.sh` (quick settings over AT-SPI, its Wi-Fi page opened by a reader) and
`tests/a11y/settings_a11y.sh` (Windows-style chosen and the Taskbar page opened by a reader), `centre.rs` (the groups
folded and opened out, the list's scrolling, Focus's minutes and countdown, the note, the cards' heights, what can be clicked,
the centre beside the taskbar on each edge, auto-hidden or not), yggdrasil-conf (Focus started, ended by time and by hand, kept
in panel.conf), `quick.rs` (the networks, devices, radios and power profile read, the tiles
and sliders only for what there is, the pages' heights), and on the headless compositor
`quick_settings_opens_beside_the_taskbar_with_its_pages` (the status button, the Wi-Fi page and back, Escape, its readings
only while open), `the_notification_centre_opens_beside_the_taskbar_and_focus_ends_by_itself` (the date and time button, the
centre above the taskbar, Focus started from it and written to panel.conf, Escape, Focus's end reached with the centre closed and
Do not disturb off again, the panel's wake-ups open and closed) and `the_windows_layout_has_one_taskbar_that_moves_to_any_edge` in `packages/compositor/tests/apps.rs`: no bar and no dock, the
taskbar at the bottom and the room it reserves, a drag to the left with its preview, the menu's Top, the lock from the menu and
a drag that then does nothing, an app's window list, a full-screen window, auto-hide, and the layouts switched both ways. The
leak test (`packages/panel/tests/leak-stress.sh`, `LEAK_LAYOUT=windows`: the taskbar's menu, quick settings, the notification centre with
the round's notification in it and the taskbar moved to every edge each round) and the churn test (`packages/compositor/tests/churn.rs`, `YGGDRASIL_CHURN_LAYOUT=windows`: the taskbar's app
buttons clicked and rested on) run in CI in both layouts. Measured on this PC (debug builds, 20 rounds each): the leak test kept
6 mappings and 2280 kB (macOS-style: 9 and 2304 kB, as before); the churn test grew the compositor by 1.1 MB and the panel by
0.25 MB (allowed 6 and 3 MB), the longest control request waited 61 ms and the longest gap between frames was 95 ms, and the
window list showed 377-549 ms after resting on an app (the panel waits 400 ms).
Idle, nothing more is drawn or woken: the panel's main thread woke 0 times in 10 s with the taskbar shown, 0 auto-hidden and 0
in the macOS-style layout (the build before: 2 and 3, the clock's minute; headless at 1600x900, debug builds, two runs each).
With quick settings open, 19 in 10 s (its readings and the clock's seconds, as Fylgja's open card); closed again, 0 and 1.
With the notification centre (2026-12-04, the same way over 60 s, so each count holds the clock's minute): closed and Focus
off, the main thread woke 3 times in either layout, twice each (the build before: 3 and 3 macOS-style, 3 and 7 Windows-style);
a Focus running with the centre closed, 3; the centre open, 3; open with a Focus counting down, 6. The leak test kept 6
mappings and 2280 kB Windows-style and 9 and 2304 kB macOS-style, as before. With the layout in Settings, Win+A and the
reader's names in quick settings (2026-12-04, the same way): 3 in either layout, twice each, as the build before; the leak
test again kept 6 and 2280 kB Windows-style, 9 and 2304 kB macOS-style.

Known limitations: Quick settings has no spatial sound and no
brightness for external monitors (DDC), and its Wi-Fi page lists seven networks at most. Fylgja, opened by its keys, hangs from
the screen's top edge without its section titles (the top bar draws them). The notification centre shows no app's buttons and
no reply field (as Fylgja's list), counts Focus down in whole minutes, cannot be moved through with the keyboard beyond Escape,
and forgets the month folded away and the minutes chosen when the panel restarts (a running Focus is kept).

## Known limitations and laptop notes

- **Left buttons for non-GTK windows** (the Hyprland desktop of 2026-10-11). Hyprland drew
  no title bars. Qt, Electron and Firefox windows followed their own settings. The `hyprbars`
  plugin could draw macOS-style buttons on every window, but I did not know its Lua
  configuration syntax for Hyprland 0.57 and did not guess.
- **Dock is not COSMIC's dock.** It copies the look (translucent rounded shelf), not
  its behavior (applet-based, panel integration).
- **The bar has no popups** (no slider panel for volume or Wi-Fi); clicking opens the
  matching app (pavucontrol, nm-connection-editor, blueman). A Quickshell shell like
  Omarchy's would add them; it needs the Omarchy repo's packages, which LykanOS (formerly
  Chymaera OS) also has not adopted. **Now:** this was Waybar; Yggdrasil's own panel replaced it, with drop-downs of its own
  (the battery's, the volume and brightness pop-up).
- **Battery** (2026-11-13): on a laptop, the battery sits beside the clock; its drop-down has the power mode and the charge
  limit, and Settings > Power the same (Settings' `battery` helper, a bar add-on). Brightness is in the volume and brightness pop-up.
- **Tablet mode and rotation** (2026-11-13, for a 2-in-1 such as the ThinkPad X1 Yoga): `/usr/lib/yggdrasil/tablet watch`
  (packages/laptop, in Settings' package, autostarted; it says "off" and stops on a computer without an accelerometer or a
  tablet-mode switch). Folding the screen back flips the switch; the compositor gets the switch's event and runs `tablet mode
  on` or `tablet mode off`, which tell the watcher. Folded, the built-in screen (eDP) follows the accelerometer through
  iio-sensor-proxy: the watcher gives the turn to the compositor through yggdrasil-wm (the control socket's `transform`), and
  the compositor turns the touchscreen and the built-in pen with the screen so a touch lands under the finger; opened, it goes
  upright. The sensor is claimed only while it is followed. The compositor keeps the turn when it reads Settings' monitors.lua
  again. The on-screen keyboard (wvkbd from the AUR, Agora's "On-screen keyboard") shows while folded and no keyboard
  is plugged in by USB or Bluetooth (read from /sys, no input device is opened). It types through the compositor's
  zwp_virtual_keyboard_v1 (since 2026-12-01; the compositor's README, "Sandboxed programs" and "On-screen keyboards"), which
  sandboxed programs are not offered. Super+Ctrl+O and the top bar's keyboard button show or hide it on demand, folded or
  not, through `yggdrasil-osk` (the watcher is told `osk toggle`; the choice holds until the laptop is folded or opened again;
  on a computer without tablet mode `yggdrasil-osk` keeps the keyboard itself until the next press; ACCESSIBILITY.md, item 8).
  The lock screen asks the watcher (`keyboard?`) and shows its own keyboard while wvkbd is wanted. Settings > Displays: Lock
  rotation, and the keyboard switch (~/.config/yggdrasil/tablet.conf). The turn direction and the touch
  turn have not been checked on a laptop yet.
- **The dock with a finger** (2026-12-01): a tap is a left click (the app opens, comes forward or is minimized) and a long press
  (half a second) is the right click: the app's menu (new window, close, App settings, keep in dock). A finger cannot rest on an
  icon the way the pointer does to list the app's windows, so while the app runs its menu starts with **Show windows**, which
  opens that list (with the mouse too). A pinned app slid along the dock within that half second still moves to another place.
  `packages/panel/tests/touch.sh` checks it on the headless compositor.
- **Fingerprint reader** (2026-11-13): fprintd and libfprint are an online component (Agora's "Fingerprint reader"; the
  installer ticks it when a reader libfprint supports is plugged in). Settings > Users > Fingerprint enrols a finger (fprintd
  asks for your password through the polkit agent) and removes them. **Fingerprint for sudo** is a switch there, off until you
  turn it on: `pkexec /usr/lib/yggdrasil/fingerprint sudo on` (org.yggdrasil.fingerprint.sudo, an administrator's password every
  time) puts a marker line and `auth sufficient pam_fprintd.so` at the top of /etc/pam.d/sudo; "sufficient", so no finger
  (Ctrl+C, the time running out, no reader) falls through to the password as before. `sudo off` takes exactly those two lines
  out. The lock screen, the password boxes (polkit) and the login screen do not take a fingerprint.
- **Weather privacy:** Open-Meteo and aviationweather.gov receive the coordinates of the
  place you set (never guessed from your IP). See WEATHER.md.
- **`minos` had no package yet** (2026-10-11), so the `SUPER + SHIFT + F` binding did not
  open it on an installed system. **Now:** `packages/pkgbuilds/yggdrasil-minos` packages it.
- **Package names**: all but the CachyOS/our-own ones were checked against Arch's live
  package database (84 of 97 found). Not found there and so unverified: the
  `linux-cachyos*` kernels, `proton-cachyos`, `protonup-qt` (likely AUR or a CachyOS
  repo), and our two local packages (`calamares`, `proton-pass`).
- Nothing here has run on a real GPU. Chymaera's (now LykanOS's) equivalent was boot-tested only with
  software rendering in a VM.

## Seeing the real desktop in a VM

The built ISO is booted in QEMU/KVM (WSLg cannot run Hyprland or Plasma's compositor):

    scripts/vm/run-iso.sh iso|disk|new      # boot the ISO, the installed disk, or a fresh disk
    python3 scripts/vm/qmp-shot.py out.png [--key meta_l-ret] [--click X Y]   # screenshots, no window
    python3 scripts/vm/serial.py "command"  # a root shell on the live system's serial console

Software rendering, so it is slow and says nothing about GPU behavior. Your two monitors cannot be
reproduced here.

Bugs this found that no static check could (all fixed):
- `foot.ini` used the section name `[colors]`; foot 1.28 renamed it `[colors-dark]`, so the terminal never
  became translucent.
- Opening the launcher changed the bar's "active app" label to `fuzzel`, widening the bar; on a narrow
  screen the right-hand end (including the power button) was pushed off the edge. The label now ignores
  fuzzel. The VM's window opened at 640x480, which made it obvious.
- fuzzel's default theme is bright cream; it now matches the desktop (`fuzzel/fuzzel.ini`, checked with
  `fuzzel --check-config`).
- No wallpaper meant nothing for the bar or blur to sit on; added a placeholder (`scripts/gen-wallpaper.py`).
- The explorer had no desktop entry, so the dock showed a broken icon.
- An empty capsule showed in the bar when no window was open.

Mouse use is the way to drive it in the VM window: Windows keeps the Super key for itself.
Verified working there by screenshot: bar, dock, tiling, rounded translucent windows, the launcher, the
power menu (no Hibernate entry, as designed), and the explorer and weather running inside it.
**Not verified:** actual blur strength (no GPU), `rounding_power`, your multi-monitor layout, VRR.

## Bar layout (updated) and the global menu

- **Left:** launcher, workspaces (only existing ones, max 9, a `+` while fewer than 9), then the
  focused app's name in bold (`hyprland/window`, with friendly names for common apps). With no
  window focused the name disappears and it is the plain bar.
- **Right:** Spotify controls, floats/activity, weather, network, Bluetooth, volume, clock, power.
- **Tabs in the title bar** is the browser's own client-side title bar, not something the desktop
  does: Chrome/Chromium/Brave on Linux do it unless "Use system title bar and borders" is on, and
  Firefox does it by default. They take their button side from `gtk-decoration-layout`
  (`close,minimize,maximize:`, already set), so the buttons sit on the left.
- **Global menu (File, Edit, View... in the bar) is NOT built.** SmallSur, which this was taken
  from, is an XFCE theme: XFCE's panel hosts `vala-panel-appmenu`, and Waybar has nothing like it.
  It needs a small service (`labyrinth-appmenu`) that implements the `com.canonical.AppMenu.Registrar`
  D-Bus name, follows the focused window through Hyprland's socket, reads that app's menu over
  `com.canonical.dbusmenu`, and draws it in the bar. Apps that publish a menu that way: Chromium
  family and Electron apps (VS Code, Obsidian), Qt apps with the appmenu platform theme, and GTK3
  apps with `appmenu-gtk-module`. GTK4, Firefox and Spotify do not, so for them the bar would show
  only the app name. Minos would get its own menu entries natively.

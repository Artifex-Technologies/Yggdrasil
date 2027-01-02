# Settings > Apps, Developer options, and the per-app controls

Code: `packages/settings/src/appmgr.rs` (what is known about each app, and changes to it),
`apps_ui.rs` (the pages), the power-limit helper `packages/power-helpers/src/powerlimit.rs` (installed as `/usr/lib/yggdrasil/powerlimit`), and, for the per-app network rules and sandbox, the operating system's launcher declared in its
`apps` integration (INTEGRATIONS.md; on Labyrinth `labyrinth-launch` and `labyrinth-appnet`, tested in Labyrinth's repository).
`cargo test` in `packages/settings`.

## The layout

I reorganised Settings on the model of a tablet's settings (its structure, not its look; the colours stay Yggdrasil's):
the sidebar holds grouped rows with the open page as a filled pill in the accent colour, and each page is rounded cards of
rows, a row that opens a page ending in ›, and a small grey note under a card where it needs one. The sidebar's groups, in
order: Connections, Devices (Battery last, after Power), Personal (General at its top, then Accessibility, Appearance, Cloud
Storage), Apps, Privacy & security, System (Users, then the assistant). Settings opens on General all the same. Minos's own
settings (new windows and tabs, hidden items, the transparent window) are in Minos itself (Menu > Settings,
[docs/keys/minos.md](keys/minos.md)), since Minos is a system app.

- **The way back** (`src/nav.rs`): one header above every page, outside the scrolling part, shows the path ("Appearance ›
  Wallpaper") and, on a sub-page, Back. Back, the mouse's back button and Alt+Left go up one level at a time; a click on the
  open page's sidebar row returns it to its first level. Each level keeps its own scroll position; a level just opened starts at
  its top. Before this a sub-page's own back button scrolled away with the page (the new level kept the old one's scroll
  offset), so the way back was often out of sight.
- **Small windows and large text:** the text size is a zoom of the whole window, so at 200% a window has room for half as
  much. Settings opens as many times larger as its text (`packages/yggdrasil-ui/src/winsize.rs`: `open`; eframe takes that
  down to the screen, the compositor to the room beside the bar and the dock), and its smallest size grows with the text
  (`keep`), as far as the screen has room: on a 1366 x 768 laptop at 250% that is 1350 x 627 pixels, all that the bar and the
  dock leave. A text size changed while the window is open leaves it as large as it is, unless it is now smaller than the smallest size: then
  it grows to that. A maximized, full screen or snapped window keeps its place, and gets the size when it is a free window again.
  (Opened again, it has the size it was last closed at, as every window on Yggdrasil.)
  Under 800 points of width (`NARROW` in main.rs) the sidebar makes way for the page, as
  in Windows 11's Settings: a button at the top left opens the list over the page with the keyboard in its search box, and
  choosing a page, Esc or a click beside it closes it. A row whose control does not fit beside its text has it on a line of its
  own under the text (`ui::row_with`; never in a page 700 points wide or more, so the usual window looks as before), a row of
  options goes on in a second line (`ui::segmented`), and so does a line of buttons (`ui::line`). A question, a form or the colour
  picker over the page is as high as the window at most and scrolls: `ui::dialog`, `ui::modal` and the colour button all go
  through `ui::over_page`, and nothing else in Settings may put a window over a page (the test below looks for that in the
  sources). In a window lower than 280 points the bar of Free up space is the end of its page, which has no room over it.
  Where the line at the top has no room for the page's whole name, the page begins with it.
  Test: `src/sizes.rs` lays out every page in windows from 1060 x 720 down to 403 x 176 points (a 1024 x 600 screen at 250%),
  in half of a 1366 x 768 and of a 1920 x 1080 screen at 250% (273 x 257 and 384 x 390 points, where a window put to one side
  goes), and in the small ones of a 1366 x 768 and a 1280 x 800 screen with letters as wide as OpenDyslexic's too (egui's own
  font made 1.7 times larger stands in for it: the font's file is not on every computer; half a screen is tried in the usual font
  only). It fails, with the page, the size and the thing, when something is cut off or outside the window at a side, is cut short
  with dots, is painted over the sidebar or over other words, or cannot be seen whole by scrolling, whether it is out of reach or
  a box, something painted or another control hides it. It also fails when a control is too small to press or has no name for a
  screen reader: what is set in it, an example of what goes in it and the unit after a number are none. A row names its control
  after its title; one outside a row gets its name with `accessible_name`. It finds the pages by itself: each in `PAGES`, on
  each made-up system in `tests/fixtures` with the integration files in `tests/os` (never this computer's own; one system has
  none), then every page that a row or an (i) opens and what every button ending in "…" asks; it unfolds what is folded and
  opens every drop-down, menu and colour. A page that looks the same on several of the systems is laid out once. What nothing of
  these leads to is listed in `more` there, the two small windows with the graphics card's and the processor's readings in
  `readouts`, and a window over a page that was never laid out fails the test too; a state drawn inside a page is not missed by
  itself. Known not to be laid out: the folders chosen for an app, the form for a device's name, the wired network, a laptop's
  Cooling, a mouse's DPI and polling rate, the note with "Set again" on Fonts and an alert's explanation with its link (in both,
  words and a button share one line that wraps, which the test takes for words over a button). A test of the test plants things
  that are out of the window, hidden or without a name, and expects each to be found.
- **General** is the page Settings opens on: About, Software update (below; the system's version beside it), Storage (each disk's use, read when the page opens, and Free up space: [The pages](#the-pages)), Date & time, Keyboard (Peripherals > Keyboard) and
  Language & region (`localectl`: the system's language for every account, and a separate format region when there is one).
  **Weather** (`src/weather_ui.rs`, only while the weather is installed) has the switch "Use your computer's location", the place
  otherwise (the time zone's main city, or one found by its name), the units, where official weather warnings go (only at a place that a service
  warns for: nowhere, on the card, or also as a notification), and whether the top bar shows the Kp index of the northern lights (off, always,
  or only when it is high); it asks `yggdrasil-weather place`
  ([packages/weather](../packages/weather/README.md)). Date & time says what the weather goes by and leads there.
  About and Date & time moved here from the sidebar; the search still finds them, and `yggdrasil-settings about`,
  `datetime`, `storage`, `language` and `weather` open them inside General (the panel's notification about a nearly full drive opens
  `storage`: [NOTIFICATIONS.md](NOTIFICATIONS.md)). A page inside another is marked by `parent()` in main.rs.
  **Software update** (`src/sysupdate.rs`; laid out like Windows 11's Windows Update page, drawn in
  Yggdrasil's look) has a big update icon with a badge (a green check when up to date, an accent dot when updates wait, a
  shield when the assistant approved them), "You're up to date" or "6 updates available" with "Last checked: today at 21:20"
  (12- or 24-hour as the panel's clock), and Check for updates. When the list is not the update servers' own, the line says why
  (one did not answer, the refresh failed here, they were not asked, or another check was still running), and an empty one reads
  "No known updates", without the green check; Agora's Updates page says the same, and "Not checked yet" while updates are
  paused and it has not looked. When only packages that joined the operating system wait (the `joined` command of its `packages`
  integration, [INTEGRATIONS.md](INTEGRATIONS.md)), it reads "1 new package available" with the accent dot, and Available updates
  counts them and has a button to Agora, which installs them. Checking needs no root and never touches pacman's own
  databases: it is Agora's checker, moved into `packages/updates` (yggdrasil-updates) so both use one, which refreshes a
  private pacman database with `fakeroot pacman -Sy --dbpath`, as checkupdates does, and asks `pacman -Sup` for each package's
  download size and repository. A package that takes the place of an old one is an update too, and says which one it replaces.
  The private database is kept between checks in the session's runtime folder
  (`$XDG_RUNTIME_DIR/yggdrasil-updates`), only when that runtime folder is a real folder (not a link) of the user's with no
  group or other permission bits, and never by root (su or sudo -E can hand root a user's runtime folder). logind's runtime
  folder (`/run/user/UID`) is also in memory and removed at logout, and a sandboxed app cannot reach it unless it is given
  that very folder; a session that points `$XDG_RUNTIME_DIR` elsewhere gets what that folder gives. Each private package list
  that the system's own is up to date for is a link to the system's list, so it takes no memory: pacman asks a mirror only for
  a list newer than its file, which for a link is the system list's time, and writes a newer one beside the link and renames
  it over it (the system's list is never written). Only those newer lists take memory, and the next check keeps them, so it
  downloads only what the mirrors changed since; in logind's runtime folder each stays in memory until a check after the
  system's next sync, or logout (pacman downloads a list of 128 MiB at most). A system list is linked in again where the private
  one was written before it (the system synced since) or is dated over ten minutes ahead; which was written last decides, not
  the lists' dates, so a system synced back to an older list (a lagging mirror, the archive) is followed, and only a date to
  come counts (pacman asks the mirrors with a list's date, so a mirror that answered once with a date to come would have every
  later check hear "not modified").
  The private pacman.conf is written whole by each check. One check runs at a time, Agora's or Settings'; one that waits over
  two minutes for the other shows what the other has at hand, marked "(another update check was still running)", and Settings
  does not keep that answer: the next opening shows the answer kept before, and checks as it would for that one (missing or
  over 15 minutes old, and updates not paused). One that cannot use the private database otherwise (no runtime folder of the
  user's alone, root, a list that cannot be linked in) shows what pacman's own databases know, marked "(the update
  servers weren't contacted, so the package lists may be out of date)". Both give the download sizes. An update line whose
  name or versions hold anything but what package names and versions are made of is dropped. The page checks when it opens if the last check is over 15 minutes old (and updates are not paused),
  and on the button; never in the background (there is no timer). The last answer is kept in
  `~/.local/state/yggdrasil/system-updates` (`$XDG_STATE_HOME` when that is an absolute path), so the page shows it at once.
  Only Settings reads or writes it, and it is not in the cache, which a sandboxed app can be given (Flatpak's xdg-cache). It
  is written whole beside it and renamed in, never through a link left there, and read back only when it is 1 MiB at most,
  an update line only when its name and versions hold nothing but what package names and versions are made of.
  **More options**:
  - **Available updates** (the count): every update with old -> new version, size ("downloaded" when pacman's cache has it)
    and repository, grouped Kernel, Drivers and firmware, System (the core repositories), Apps and libraries; "Update in
    Agora" opens Agora's Updates, which installs them (one administrator password, its progress and cancel). Settings runs no
    package command.
  - **Pause updates**: "Pause for 1 week" (Resume while paused): no automatic checks, neither this page's on opening nor
    Agora's at its start and every half hour (`yggdrasil_updates::pause`, `~/.local/state/yggdrasil/updates-paused-until`).
    Asking by hand still works, and pacman in a terminal is never held; Game time already holds updates during games.
  - **Update history**: every package transaction in pacman's log (`/var/log/pacman.log`, readable by all), newest first (the
    newest 300), each opening to the command that ran it and every package updated, installed, removed, downgraded or
    reinstalled with its versions; a terminal's `pacman -Syu` and Agora's updates alike. The parser is
    `yggdrasil_updates::history`, kept apart from the window so an assistant can use it to tell which update came before a
    problem (the hook for Sarina's update follow-up).
  - **App updates** opens Agora's Updates (apps, Flatpaks, our own packages). No count: Agora works it out live (yay and
    Flatpak over the network), which is not cheap enough for this page.
  - **Firmware** (`src/firmware.rs`; `yggdrasil-settings firmware` opens it): firmware for the BIOS,
    Thunderbolt, docks, fingerprint readers, disks and other devices, through fwupd, from the Linux Vendor Firmware Service
    (LVFS, fwupd.org), where Lenovo, Dell, HP and other makers publish it; no account. I put it here, next to the system's
    updates, because it is an update like them (Windows and macOS keep firmware in their update page too); About only
    describes the computer, and the Devices pages set devices up. The row shows how many updates wait, once the page was
    opened.
    - **Reading** is `fwupdmgr get-updates --json` (every device LVFS has firmware for, with its newer releases) and
      `fwupdmgr get-remotes --json` (when LVFS's list was last fetched): what fwupd already knows, on this computer; neither
      contacts LVFS, neither needs a password. Read when the page opens and after a refresh or an update; nothing is read on a
      timer.
    - Each **update** shows the device, its maker, the firmware on it now -> the new one, the download size, the urgency when
      it is high or critical, and the release notes' summary (their first paragraph; "Release notes" opens all of them). A
      device fwupd cannot update right now says why ("Plug in the charger first", "Open the lid first") and has no Update.
      Devices updated already that wait for a restart are listed under **Waiting for a restart**; the ones with LVFS's newest
      firmware are named in a line.
    - **Update** asks first ("Update System Firmware to 0.1.32?", with what to mind: the charger, not unplugging the device,
      the TPM's recovery key when the firmware is measured by the TPM, and that some firmware is written at the next
      restart), then runs `fwupdmgr update --no-reboot-check --no-metadata-check DEVICE-ID` as me: it never restarts the
      computer and never fetches the list by itself. fwupd asks polkit with its own actions: an active local user may
      install firmware LVFS signed without a password (`update-internal-trusted`, `update-hotplug-trusted`); anything else asks
      for an administrator's password through the desktop's password box. Without a terminal fwupdmgr asks nothing and writes
      its progress ("Downloading…: 45.0%"), which the page shows as a bar; then it reads the list again and says how it
      ended: installed; written at the next restart; not updated, with the reason, when the device is still on its old
      version (fwupdmgr ends well when it skipped a device, say because the charger was pulled out meanwhile); or fwupd's
      own error.
    - **Refresh** runs `fwupdmgr refresh`, which downloads the list from LVFS, and only when pressed; the page says so under
      the button. fwupd itself does not fetch a list that is less than a day old ("The list was already downloaded within the last day").
    - Without fwupd (no `/usr/bin/fwupdmgr`), one line points to Agora's "Firmware updates" component (Open in Agora), with
      **Install** when this computer's device offers list it (the same install as Peripherals > Device software:
      `/usr/lib/yggdrasil/device-offers --install ID`).
    - Fixture: `tests/fixtures/firmware.json`, a made-up laptop with two updates (its system firmware and its fingerprint
      sensor) and a disk that is current, in fwupdmgr's own JSON (fwupd 2.1). The JSON shape comes from fwupd's source
      (libfwupd's `fwupd_device_add_json`, `fwupd_release_add_json`; `fu-util.c`'s get-updates and progress output), since
      fwupd is not installed on the computer I built this on. Tests: parsing it, errors and device problems, release notes,
      the command lines, an update run against a stand-in for fwupdmgr (never the real one) with its progress and outcome,
      and the page drawn headless (it asks before an update; without fwupd it points to Agora).
  - **Help > Help with updates**: a few lines on what each part does.
  **Validated before installing**: Sarina (optional) is to try updates in a Limbo guest before they are installed (her
  limbo-validate, with a profile I write). Not built yet; the hook is `sysupdate::validation`: with no assistant, or one whose
  integration names no `update_verdict` file (docs/INTEGRATIONS.md), nothing is said; with the file, "Not tested yet.
  Sarina's update check comes later" until its verdict covers exactly the updates available now. Only "approved" turns Check for updates
  into **Install updates** (which opens Agora's Updates) and the badge into a shield.

- **Battery** (`src/battery.rs`; in the sidebar only on a computer with a battery of its own, a power_supply of type
  Battery that is not a device's): the charge in large type with "Last charged to N%" and a bar (a line at the charge
  limit), the last ten days as bars of the battery used each day while unplugged, App and system activity, Battery health
  (maximum capacity, charge cycles) and the charge limit, which moved here from Power (Power keeps a Battery row that opens
  it, and the power mode). Nothing runs in the background for it: UPower already records the charge (its files in
  /var/lib/upower are readable by root only, so the same samples are asked for over D-Bus with GetHistory), and an app's
  share is the processor time of the systemd scopes the launcher starts it in (lapp_*.scope, app-*.scope, matched to apps by
  yggdrasil-appusage), against the rest of the session. Both are read when the page opens and every 30 seconds while it is
  open. The apps' share counts the apps open now; apps already closed would need a small record kept in the background,
  which I left out.

- **Wi-Fi & network** (`src/wifi_ui.rs`): joining goes through `packages/netjoin` (shared with the installer), NetworkManager's
  AddAndActivateConnection over D-Bus with the password inside the message. A password no WPA or WPA2 network can have (under 8
  bytes, or over 63: a letter with an accent counts as two) is said to be too short or too long at once, and NetworkManager is not
  asked. A refused password is said in the same place, and the desktop's password box does not open for it.
  A network that joins but gives out no address (NetworkManager's "IP configuration could not be reserved" or "the base network connection was interrupted", as a phone's
  hotspot does with a weak mobile signal) is said in plain words (`src/noaddress.rs`): the first time "Joined NAME, but it gave no
  address this time", the second in a row "Joined NAME, but it isn't giving out an address", with the phone's signal to
  check. Other networks ends with
  **Join hidden network…**: the name, the security (None or WPA/WPA2/WPA3 Personal) and the password, for a network that does not
  broadcast its name (the profile is marked hidden). The join window shows the address the network will see, with a Copy
  button: the adapter's own one, or, while NetworkManager's configuration gives each Wi-Fi network a private address (as
  Labyrinth's Heimdall does), "a private address just for this network" and the choice **Use your computer's real address (for networks
  that reserve or allow specific addresses)**, which gives the new profile `cloned-mac-address=permanent` and shows the adapter's
  permanent address. A saved network's own page keeps its Private address choice (Private, New each time, Real, Custom) as
  before. Heimdall's Wi-Fi guard switches a profile on a network it does not trust back to a private address after it
  connects; trusting the network in Heimdall keeps the real one.
  A known network whose name is heard only from routers it was never joined through (none of the addresses heard with the
  name is in the profile's `seen-bssids`: a café or a neighbour using the same name) says "Same name, but from a router your
  computer has never joined", and a click on it asks **Join this network anyway?** first (its password would go to that router). When
  nothing is heard with an address, or the profile remembers none, the row behaves as before. NetworkManager's own auto-join
  does not ask Settings: on Labyrinth, Heimdall's `heimdall-wifi-aps` holds that join (Heimdall's docs/WIFI_TRUST.md).
  Below a saved Wi-Fi network's Heimdall card, **Wait for a VPN before updating** is one switch for every network that is not
  trusted ([GAME_TIME.md](GAME_TIME.md), "On an untrusted Wi-Fi network"; `src/netwait_ui.rs`); without Heimdall it is not
  there.
  There is no **Scan again** button: while the list, or a Wi-Fi network's own page (its "Last seen"), is on
  screen and the window is in front, Settings asks NetworkManager for a scan every 12 seconds (NetworkManager allows one
  about every 10) and reads the lists 5 seconds later (`src/wifi_live.rs`; the request is RequestScan over D-Bus in
  `packages/netjoin/src/scan.rs`). A quiet "Searching…" under the lists says so. The list stays in place as results come in:
  a network keeps its row when its signal changes, a new one is added at the end, one not heard in the last scan is faded
  ("Not seen in the last scan") and one not heard for two minutes goes. Nothing is scanned while the page is closed, the window is
  in the background or minimised, a network is being joined, or Settings has quit; the scanning thread then waits without
  waking. Tests: the schedule (never more often than every 12 s, also when the page is closed and opened again) and the list
  order, without NetworkManager; the request against a made-up NetworkManager on a private socket.
  **Several connections at once** (`src/multilink_ui.rs`, shown when Heimdall's `heimdall-multilink-git` is
  installed; Heimdall/docs/MULTILINK.md) has its own page under the lists. It has the switch, every connection with its role
  (**Use**, **Backup only**, **Off**), and under **Limits** a largest share of new connections (none, 25, 50 or 75%) and a
  data cap in MB per day or month. While the feature is on, each connection's line shows its speed now and its share of new
  connections, and the top line shows the combined speed. Notes under the cards say when it helps and when it does not: the
  connections must reach the internet by different ways (Wi-Fi and Ethernet from one router do not), one download over one
  connection is never faster, sites may ask for a login again, and it pauses with a VPN on. A **How** row (Heimdall's best
  mode, HEI-88) chooses **The better one** (one connection at a time: the Wi-Fi or Ethernet while it is good,
  a phone while the Wi-Fi drops, loses checks or lags; connections stuck on the poor one are closed so programs reconnect) or
  **Spread**; in best mode the top line says which connection new ones take and why, and a poor connection's line says why
  and when it counts as good again. Changes run `pkexec /usr/bin/heimdall-multilink on|off|mode|set ...` (the administrator's
  password, remembered for a few minutes). The figures come
  from the service's status file once a second, and from `heimdall-multilink status --json` every 5 seconds while it is off.
  They are read only while the page is open and the window is in front, and the window is woken only when they changed.
  **Connect before sign-in** (`src/netgate.rs`, shown when Heimdall has its `heimdall-net-gate`;
  Heimdall/docs/NET_GATE.md) is one switch under the lists for the whole computer, Wi-Fi and Ethernet alike. On, saved
  networks connect when the computer starts, as always. Off, there is no network from power-on until someone signs in, and
  none once the last person has signed out. Settings reads `heimdall-net-gate get` and changes it with
  `pkexec /usr/bin/heimdall-net-gate set yes|no`, so the change asks for the administrator's password; switching it off
  takes effect at the next sign-out, switching it on at once. Switching it off can work and still come with warnings (the
  computer may lose a disk it has over the network): each line the gate writes then stands under the switch in amber.
  A saved network's Heimdall group (`src/wifitrust.rs`) also has **Network type** (Home router, Mesh,
  Phone hotspot, Travel / hotel, Other) under the trust level and the discoverable switch, with what Heimdall makes of the
  choice under it. It is read with `heimdall-wifi-guard kind --uuid UUID` when the page opens and set with `pkexec
  /usr/bin/heimdall-wifi-guard kind KIND --uuid UUID` (polkit's default: the administrator's password), then read again. On an
  untrusted network the list is shown off with "Trust this network first", and the guard is not asked. Heimdall has no
  suggestion of its own yet, so none is shown (the to-do is in Heimdall's docs/WIFI_TRUST.md).
  A saved **wired** network's page has a Heimdall group too (`wired_trust_group` in `src/wifi_ui.rs`, the
  model in `src/wifitrust.rs`; Heimdall's docs/WIFI_TRUST.md, "Wired networks"). A wired network is untrusted (a hardware
  address of its own, no computer name sent) until made home. **This is my home network** has **Make it home**, with **Keep
  my real hardware address** (for a router that reserves an address for this computer) beside it; it runs `pkexec
  /usr/bin/heimdall-wifi-guard trust --home [--real-address] --uuid UUID` and works only while that network is the one
  connected (the guard binds home to the router it sees; otherwise the button is off and a note says to connect first). A
  home network shows **Forget** (`pkexec /usr/bin/heimdall-wifi-guard untrust UUID`) and, while connected, whether the
  hardware address there is the real one. The state is read from `heimdall-wifi-guard status` when the page opens and after a
  change: the line `  NAME: home (wired), router ...`, and for the connected one `wired now: NAME, LEVEL; a hardware address
  of its own here: yes|no`. A Heimdall without that line for the connected wired network gets "Update Heimdall to use this".
  Also, a device's page in **Devices** has **What it is**: "This device is" with TV or streaming stick, Phone
  or tablet, Computer, Game console, Speaker, Printer, Smart-home device, Router or Other, correcting the list's guess (the
  grey line names the guess once corrected, and the list offers the guess back). The security integration keeps it: its
  `devices_kind` command (Heimdall: `heimdalld lan kind`, docs/INTEGRATIONS.md) runs through pkexec with the hardware address
  and the kind, and the list's `owner_kind` is shown over `kind` everywhere in Devices. Without `devices_kind` the guess is
  shown and cannot be changed. Nothing is polled for either: both are read when their page opens and after a change.

- **Bluetooth** (`src/bluetooth_ui.rs`), laid out like Wi-Fi: the switch; My devices (paired, each Connected or Not
  connected; a tap connects, the (i) opens its page with its kind, battery, maker, address, Connect/Disconnect and Forget
  this device, asked twice; the maker comes from Heimdall's lookup in the IEEE's lists, as on the Wi-Fi pages, for a public
  address, and a random one, which the device makes up and changes, says "Private address"); Other devices, found while the page is open (a tap pairs, trusts and connects; a code to compare or
  type comes up in yggdrasil-polkit, BlueZ's agent); then the game controllers as before. The search is a BlueZ discovery
  session on a D-Bus connection of the page's own, read every two seconds and dropped when the page is left (BlueZ ends a
  client's discovery when its connection closes, so it stops even if Settings is killed). The "Searching" mark stands still:
  a turning one redrew the whole window several times a second (15% of a core with software drawing).

- **VPN** (`src/vpn.rs`, under Connections): NetworkManager's VPN and WireGuard connections with a switch each (`nmcli
  connection up/down`) and their state; Tailscale when it is installed, its state and a switch (`tailscale up` / `down`,
  nothing else of it touched); and Add VPN configuration: WireGuard from a pasted or chosen .conf (read in Settings and handed
  to NetworkManager with AddConnection over D-Bus, the private key inside the message, never in a file of ours), OpenVPN
  from an .ovpn file (`nmcli connection import`; offered only with the networkmanager-openvpn package installed), IKEv2 with
  a user name (`nmcli connection add type vpn vpn-type strongswan`; the password is asked by NetworkManager's agent when it
  first connects; offered only with networkmanager-strongswan). With neither plugin the form is WireGuard's, without a Type
  choice. The security monitor owns the network's
  security policy; this page is only the user interface. `yggdrasil-settings vpn:add` opens Add VPN configuration.

- **Peripherals > Camera and Microphone** (`src/media.rs`): rows on Peripherals only when the computer has a camera (a
  capture node in /sys/class/video4linux) or an input device. Camera: each camera, which one is the default (WirePlumber's
  default video source, `wpctl set-default`) and a live preview of it while the page is open (ffmpeg reads the camera and
  hands raw frames over a pipe, five a second; it is stopped when the page is left; without ffmpeg there is no preview).
  Microphone: the input device, a level meter while the page is open (`pw-record`, 16 kHz mono, the loudest sample of each
  50 ms; stopped when the page is left; without it no level row), volume and mute. Sound keeps the output and a row to Microphone.

- **Private microphone** (`src/privmic.rs`): a switch on Security under Privacy, and the same switch under
  Peripherals > Microphone. Heimdall's "Microphone (private)" sits between the real microphone and every app (calls in the
  browser, Teams, Zoom, Webex, Discord, recorders), and takes out the sounds that can place or date a call or a recording:
  aircraft overhead (their pitch glide can be matched to public flight tracks) and mains hum (it follows the power grid's
  frequency, which is logged). It is on by default; I turn it off for music, where the full bass matters. Settings only asks
  and switches: `heimdall-private-mic status --json` when the page opens (and with the page's usual reading while it stays
  open), `heimdall-private-mic on|off` when the switch moves (argv, no shell; it takes effect at once and is kept). Without
  Heimdall's program the row is not there (on Microphone not the card either); on but with the node missing it says to log
  out and in again. How it works
  and what it cannot do is in Heimdall's docs. On Labyrinth OS Sarina's voice input records the private microphone like every
  app; there is no exception and no switch for one.

- **Sarina's voice input uses the real microphone** (LykanOS only): a second switch under Private microphone, off
  by default, shown only when /etc/os-release says `ID=lykanos` and `heimdall-private-mic status --json` says
  `"lykanos":true`, and only while the private microphone is on. On, the one stream of Sarina's voice questions (the panel's
  Super+S recording, which names itself with the node property `heimdall.private-mic.exempt = "sarina-voice"`) records the
  real microphone; every other app stays on the private one. It runs `heimdall-private-mic sarina-raw on|off` (argv). The
  property is on every voice recording and means nothing unless that switch is on, so Labyrinth OS ignores it.

- **Disguise my voice**: a switch under Private microphone, off by default, and while it is on a "Voice" row
  with Lower or Higher. The private microphone then shifts my voice's pitch and formants, with a little variation per
  session, so it is not recognised at a casual listen. The row's grey line says plainly that a determined listener can partly
  undo it (it is light signal processing; how and how well is in Heimdall's docs/VOICE_DISGUISE.md). It runs
  `heimdall-private-mic disguise on|off|lower|higher` (argv, as my own user like the other two switches: the setting lives
  in my WirePlumber, so no password is asked) and reads `"disguise"` and `"disguise_preset"` from `status --json`. It is
  shown only while the private microphone is on (off, apps record the real microphone) and only when Heimdall's program
  reports the disguise (an older one leaves the fields out, and the row stays hidden).

- **The privacy pack** (`src/privpack.rs`): four more switches in the same Privacy card on Security, one per part,
  all on by default. I want people safe without having to find these, so off is the choice that needs a click.
  - **Check downloads**: Heimdall's downloads guard (`heimdall-fileguard`, a user service) looks at each finished download
    (~/Downloads and the torrent clients' download folders) and says in a notification when the file would contact a server
    as soon as it is opened (an Office template on the web, a PDF that opens a web address by itself, a playlist or shortcut
    pointing online). It never changes the file. Without the program there is no row (nor one for my folders).
  - **Remove hidden info in Minos**: shows Minos' right-click entry (docs/keys/minos.md), which writes a copy without the
    place a photo was taken, the device, the author and the rest. No row without `heimdall-strip`.
  - **Viewer apps ask before going online**: the per-app network rules start PDF viewers, office apps, image viewers and media
    players on "Ask", so the first time one tries to connect a notification asks. This one is the system's setting for the
    person, so it runs `pkexec NETWORK viewers on|off` (NETWORK is the apps integration's `network` command,
    docs/INTEGRATIONS.md) and asks for the password; the page reads `NETWORK viewers status --json`
    (`{"on":bool,"apps":[ids]}`). No row when the system's rules have no such command.
  - **Warn about look-alike names**: Settings > Apps and Agora put "Look-alike name" beside an app whose name imitates another
    (a Cyrillic а in "Vivаldi", fullwidth or mathematical letters, invisible or direction-changing characters). The app's page
    then says why in plain words, shows the name with its hidden characters written out (`<U+200B>`), and the program it
    really starts. The check is Unicode's TR39 in a small form (`yggdrasil-ui/src/lookalike.rs`, the same file as Heimdall's
    and Labyrinth's), so every place decides the same way.

  The three switches that belong to the person (downloads guard, Remove hidden info, look-alike warnings) are one file,
  `~/.config/heimdall/privacy.json`: `{"downloads_guard": true, "remove_hidden_info": true, "lookalike_warnings": true}`. Each
  is on unless the file says `false` (a missing file or key is on). Settings writes it whole (a temporary file, then a rename)
  and keeps any other key; Heimdall's guard follows it by itself; Minos and Agora read it when they need it
  (`yggdrasil-ui/src/privacy_prefs.rs`). A made-up system (the screenshots' fixture) shows every switch on and changes nothing.

- **Remote access** (`src/holds_ui.rs`): a group of its own at the end of Security, for Heimdall's
  holds (Heimdall's docs/REMOTE_ACCESS.md, "Phase 4: holds"). With holds on, a critical alert about a remote-access tool I
  have not approved (AnyDesk, TeamViewer, Sunshine, Tailscale, a tunnel such as ngrok, and the rest of Heimdall's list), or
  about a command-and-control implant, makes Heimdall hold the tool: its services stopped and disabled, its connections
  cut, its program moved into quarantine. Nothing is deleted. On the page a tool that is held is called blocked.
  - **The switch**, "Block remote access tools you haven't approved", off by default. Turning it on first says plainly what a hold does
    and that the tools I use must be approved first (`sudo heimdalld remote approve ID`; `heimdalld remote list` shows the
    IDs), with Turn on and Cancel. Turn on runs `pkexec /usr/bin/heimdalld respond on` (argv, no shell): one password box,
    with the message of Heimdall's own polkit action (`org.heimdall.respond`: changing whether Heimdall holds remote-access
    tools I have not approved, or releasing a hold), and Heimdall enables and starts `heimdall-respond.path` itself where it
    does not run. Off runs `heimdalld respond off`; what is held stays held. When the switch is on but the unit does not
    run, a row says that nothing new is blocked and offers Start, which runs `heimdalld respond on` again.
  - **Each hold**: the tool, its kind, when it was held, why (the alert), and each step in plain words: the service stopped
    and disabled (and how it was before), the connections and listening sockets cut (they cannot be put back), the program
    moved into quarantine (its mode and owner) or not moved, with the error of a step that failed. Holds still in place come
    first, then the five newest released ones.
  - **Release** on each hold, and **Release all** when more than one is held: `pkexec /usr/bin/heimdalld respond release
    ID|all`. The outcome is said under the card from the exit code: 0 released (with Heimdall's own lines: what was enabled
    and started again, which program is back), 1 a step could not be undone so the hold stays (Release again tries the
    rest), 2 no such hold any more. Closing the password box says nothing.
  - **Read** as my own account when the Security page opens and after each change, never on a timer (the page's usual
    re-reading leaves this group alone): the switch file (on only when it says `"auto_hold": true`, as Heimdall reads it), the
    records `/var/lib/heimdall-holds/holds.json` (readable by all; `heimdalld respond list` prints the same as text only), and
    `systemctl is-active heimdall-respond.path`. Without Heimdall the group is not there; a Heimdall from before
    `respond on|off` (2026-12-02) is said to be too old for holds and nothing is offered.
  - A made-up system (`tests/fixtures/holds.json`: holds on, one hold released, one with a program that could not be moved,
    one fully held) shows the group and changes nothing. The tests read it, check every
    line the group says, and run the switch, Start and
    Release against a stand-in pkexec that writes down each command line and what it read, so the command lines are
    checked against Heimdall's contract; pkexec and sudo are never run.

- **Names for addresses** (`src/dnsnames_ui.rs`): a group on the security monitor's page, below "New
  connections by app", for Heimdall's switch (Heimdall's docs/ARCHITECTURE.md, "Names beside addresses"). On, Heimdall reads
  the names programs look up from the DNS cache's log and keeps each beside the address it gave, in memory only, for its
  checks of new connections; the names are never saved or shown in the alerts. Off by default. The row says the risk in
  one sentence: while it is on, every name lookup waits for Heimdall, and if Heimdall stops reading, lookups stall until it
  reads again.
  - **The switch** runs `pkexec /usr/bin/heimdalld dns-names on` or `off` (argv, no shell, on a thread of its own): one
    password box with Heimdall's own message (`org.heimdall.dns-names`). Heimdall checks that NetworkManager's DNS is its
    dnsmasq cache and refuses otherwise; its first error line is said under the group. Closing the password box says
    nothing.
  - **Read** when the page opens and after each change, never on a timer: on while Heimdall's drop-in
    `/etc/systemd/system/NetworkManager.service.d/heimdall-dns-names.conf` is there.
  - **Shown** only with a Heimdall that has the switch (its polkit action file); without one there is no group at all. A
    made-up system reads both files from its fixture and changes nothing. The tests run the switch against a stand-in
    pkexec that writes down its command line; pkexec and sudo are never run.

- **Appearance > Match wallpaper** (`src/wallmatch.rs`; [PANEL.md](PANEL.md#the-wallpaper)): beside Light and Dark, and as the first
  of the accents, in the color that the picture gives now and with a small picture on it. A line below each says what it goes by
  ("Light while the sun is up, dark after sunset", "From the picture's colors"). A click writes a line into appearance.conf, and
  the panel does the rest. Both are there only when the panel draws the wallpaper.
- **Appearance > Color scheme** (`src/main.rs`, `scheme_choice`; [THEME.md](THEME.md#colour-schemes)): a card for each scheme with a
  small window in its colours for the style in use, its name and what it is; the one in use is outlined in the accent. A click runs
  `ygg-theme apply --scheme` and makes the icons again, since a scheme has an accent of its own. That one then stands first in
  the row of accents ("Aizome's own"), and brings the scheme's accent back after another was chosen.
- **Appearance > Accent color** (`src/main.rs`, `accent_own_row`): the colours to click, and **Custom
  color**, the same picker as Peripherals > Lighting (`ui::colour_picker`: the saturation and brightness square with a hue
  slider, and a field that takes `#7c54d6`, `7c54d6`, `124,84,214`, `rgb(124 84 214)` or `hsl(258 62% 59%)`). Applying an
  accent makes every program's colours again (`ygg-theme apply --accent`, the icons), so a colour picked is applied only once
  it has stayed put for 0.6 s with no button held, and a code once the field is left or Enter is pressed (`#7c5` is a colour
  too, on the way to `#7c54d6`). The field shows the accent in use, also after a click on one of the others.
- **Appearance > Layout** (YGG-20): macOS-style (the top bar and the dock) or Windows-style (one taskbar),
  each a card with a small picture of it (`yggdrasil_ui::widgets::layout_choice`, drawn, no image files; the installer's
  Appearance page has the same cards). A click writes `layout` to panel.conf and the panel changes over at once, and runs
  `ygg-theme buttons` for the window buttons GTK programs draw ([THEME.md](THEME.md#window-buttons)); while a GTK program is
  open, a line under the cards says "Some open apps won't change until you reopen them." Under the cards
  **Window buttons** (YGG-749) puts Close, Minimize and Maximize at the Left or the Right of every window (`window_buttons` in
  panel.conf: `left`, `right`, or `auto` for the layout's own side, left in the macOS-style one and right in the Windows-style
  one; choosing the layout's own side writes `auto`). To the
  right of the two cards is the **Tiling** switch (`tiling_card`), the same in both layouts: on writes `default = tiling` to
  workspaces.conf, off writes `default = standard`, and the exceptions for workspaces 1 to 4 stay as they are. While
  "Ask each time" is chosen (on the Workspaces page, which shows the same setting) the card says so and the switch is off.
  The tiles fill the room the bar, the dock or the taskbar leave (and follow when the dock's **Auto-hide** on the Top bar and
  dock page, `dock_autohide`, takes it away or gives it back):

  ![Three windows tiled in the macOS-style layout](../assets/screenshots/tiled.png)

  ![The same in the Windows-style layout](../assets/screenshots/tiled-windows.png)

  The page under it follows the layout, never both: **Top bar and dock** (the Dock, the Top bar and their add-ons) in the macOS-style
  layout, **Taskbar** in the Windows-style one: Position (Bottom, Left, Right, Top), Alignment (Left and Centre on a bottom or
  top taskbar, Top and Centre on a side one: one `taskbar_align = start | center`), Lock the taskbar, Auto-hide, and the
  Background and Color it shares with the dock; then the Taskbar add-ons (and Proton VPN's state, while its app is installed), the Start button (its picture: the system's logo or one's own),
  the Start menu and the Clipboard. The taskbar's
  "Taskbar settings" runs `yggdrasil-settings appearance:taskbar`, which opens that page (also when Settings is already open).
  Notifications' "Notification Center pane" switch is the macOS-style layout's only (the notification center is in its place).
  To screen readers the layouts are radio buttons named after them, the edges and alignments radio buttons, the lock and
  auto-hide switches named after their rows (`tests/a11y/settings_a11y.sh` chooses Windows-style and opens the Taskbar page
  the way a reader does).
- **Appearance > Wallpaper** has a preview card on top (`src/wallpaper.rs`): the lock screen and the desktop side by side in
  the current wallpaper, style, accent, icon pack and lock screen design. The lock screen is the lock's own drawing
  (`yggdrasil-lock --preview` of the design in use, 1280x720 and made half as large, nothing locked; a likeness drawn by
  Settings stands in while it is made: the lock is a program, its design code is not a library Settings can call); the desktop
  is drawn by Settings (the top bar, a window with the accent's border, the dock with the first pinned apps in the icon pack).
  Both are made again only when one of those changes, and dropped when the page is left. The desktop there shows the part of the
  picture that a 16:9 screen shows. Below the two, small and plain, stands what the picture in use says of itself in its text
  file: its title, the place, what one sees there and who made it ([CONTRACTS.md](CONTRACTS.md), "A wallpaper's text file");
  without one there is nothing. A picture that goes through the day has **Light** under it (`src/wallday.rs`): Follows the day,
  Sunrise, Day, Sunset and Night, each with a small picture that yggdrasil-daylight draws on a thread of its own; Tab goes
  through them, Space and Enter choose, and to screen readers they are radio buttons. A choice shows on the desktop at once and
  belongs to this picture alone (the line `light` in wallpapers.conf). The line below says when the sun rises and sets today and
  which place that is for: the city chosen in Weather, or the main city of the time zone. It is worked out on this computer, and
  the place stands nowhere else. Then come the pictures to choose from, the one in use outlined in the accent with a tick (a
  screen reader hears it as "NAME, current", the name being the title, or the file's name when it has none; one that goes
  through the day has a small sun and its title on it, and is "NAME, changes with the time of day"); **Folders**: the built-in
  pictures and folders of my own (each with its path, "Not found" while it is not there, and a bin to remove it), and **Add a
  folder…** through the desktop's file chooser; and **Slideshow**: on or off, every 5, 15 or 30 minutes, every hour or once a
  day, and with it on a switch on each folder, whether the slideshow takes its pictures. These are the notch's Wallpaper
  section's choices and file (`~/.config/yggdrasil/wallpapers.conf`, `yggdrasil-conf`'s `wallpapers.rs`): a change in either
  shows in the other, and the panel runs the slideshow ([FYLGJA.md](FYLGJA.md), "Wallpaper").

- **Appearance > Fonts** (`src/fonts_ui.rs`; `yggdrasil-settings appearance:fonts`), laid out like Windows
  11's Fonts page since my first try of it the same evening: **Add fonts** at the top (the drop area and "Browse and install
  fonts"), then **System font** as two rows, **Text** and **Code and terminals**, each showing the font in use drawn in its own
  letters and opening a page of its own (Appearance › Fonts › Text, `appearance:font-text`; `appearance:font-code`), then the
  installed fonts as cards. Each kind's page lists the choices, each with a line of text in it, a plain note on what it was
  made for, and Use or In use: Atkinson Hyperlegible (the default) and Atkinson Hyperlegible Next (the
  Braille Institute's, for low vision readers), Lexend, OpenDyslexic and Noto Sans (with letters for almost every language); for code Atkinson Hyperlegible Mono (the default), OpenDyslexic Mono and Noto Sans Mono. A font
  that is not installed says so and cannot be chosen. The package depends on all six, `ttf-atkinson-hyperlegible` (Arch's),
  `ttf-atkinson-hyperlegible-next`, `ttf-atkinson-hyperlegible-mono`, `ttf-lexend`, `otf-opendyslexic` and
  `otf-opendyslexic-mono` (Labyrinth's `[labyrinth]` repository), so an update brings them to a system installed without
  them. How it works:
  - The choice is a fontconfig file (`yggdrasil-conf/src/fonts.rs`): `~/.config/fontconfig/conf.d/56-yggdrasil-font.conf`
    prefers the family for `sans-serif` (and `sans`, `system-ui`) and for `monospace`, so every program that asks fontconfig
    follows it. Only families from the list are ever written. Nothing chosen: no file, and the default.
  - **The default is a file of its own**, yggdrasil-theme's `/usr/share/fontconfig/conf.avail/58-yggdrasil-default-font.conf`
    (the source: `packages/theme/data`), linked from `/usr/share/fontconfig/conf.default` as fontconfig's own files are, so
    fontconfig's pacman hook links it into `/etc/fonts/conf.d` (and unlinks it when the package goes). It prefers Atkinson
    Hyperlegible for `sans-serif`, `sans` and `system-ui` and Atkinson Hyperlegible Mono for `monospace`, so a system with no
    56 file (installed before, or with the defaults) has them too. The theme package depends on those two fonts. At 58 it is
    read after both 56 files, so a chosen font wins, and before the distribution's 60-latin.conf (Noto Sans and DejaVu).
    `the_default_file_names_the_defaults` (yggdrasil-conf) checks that it names exactly the first of each list, and runs
    `fc-pattern` on a scratch configuration: fontconfig reads it without a complaint, it comes before a stand-in
    60-latin.conf, and a 56 file render() wrote comes before it, for all four generic names.
  - **The font chosen is the system font, the login screen's too** (no separate switch). Use writes your own
    file at once, no password, and then the computer's, `/etc/fonts/conf.d/56-yggdrasil-font.conf` (the login screen's, and
    every account's without a choice of its own), through pkexec and `/usr/lib/yggdrasil/fontconf set SANS MONO` (ids from the
    list or `-`; `org.yggdrasil.fontconf.set`, an administrator's password kept a few minutes, like the other system-wide
    changes in Settings). When the computer's file already says the same, no password is asked. Password cancelled: your own
    choice still applies, and a small note under the fonts says "The login screen uses Atkinson Hyperlegible until you set
    the font again", with "Set again" beside it (the note is read from the two files, so it is there after a restart too). The
    installer writes the computer's file. Your own file is read first (50-user.conf), so it wins over the computer's, and
    either wins over the default (58) and the distribution's Noto Sans (60-latin.conf).
  - **No size here:** text size is display scaling's and Accessibility's "Text and control size" (panel.conf's `text_scale`);
    the Fonts page no longer repeats it.
  - **GTK's and GNOME's own font names**: GTK and GNOME's settings store keep a font name of their own,
    which programs read instead of fontconfig's generic names, so a choice that only changed fontconfig left them on their
    old font. Use therefore also runs `ygg-theme fonts` (packages/theme,
    `files::apply_fonts`, on a thread of its own), which reads the choice in effect from the two fontconfig files and writes
    it in the size each place already had (11 where it had none): `gtk-font-name` in `~/.config/gtk-3.0/settings.ini` and
    `gtk-4.0/settings.ini` (X11 programs get it through the compositor's XSETTINGS, which follows settings.ini, and through
    xsettingsd's file when there is one), and with `gsettings` `font-name` and `document-font-name` (the text font) and
    `monospace-font-name` (the code font) in `org.gnome.desktop.interface`, which GTK 4, libadwaita and Electron programs
    read. The desktop portal gives sandboxed programs those same three: its Settings interface goes to Yggdrasil's backend
    for dark, light and the accent and to the GTK backend for the rest (`yggdrasil-compositor-portals.conf`), and the GTK
    backend answers `org.gnome.desktop.interface` from GNOME's settings store. For an account that never chose,
    yggdrasil-theme's `90_yggdrasil.gschema.override` names the defaults there too (Atkinson Hyperlegible 11 and Atkinson
    Hyperlegible Mono 11; GNOME's own defaults name Adwaita Sans). The first time the Fonts page opens in a run of Settings,
    and after each of these, `ygg-theme fonts --check` says which other families those places still name; when there are
    any, a note under the fonts says so ("GTK apps use Noto Sans and Hack until you set the font again") with **Set
    again** beside it, which runs `ygg-theme fonts` with the font already in use (so the default needs no detour through
    another font). A yggdrasil-theme from before `fonts` gets a plain note ("yggdrasil-theme is older than Settings"); the
    fontconfig choice applies either way. Proof: `ygg-theme`'s
    `fonts_gives_the_system_font_to_gtk_and_gnomes_settings` (a scratch home with a gsettings stand-in that answers KDE's
    old fonts: both settings.ini, xsettingsd's file and the three keys, each read and then set in its old size; `--check`
    names what is kept and writes nothing) and
    `gsettings_takes_a_font_name_as_fonts_gives_it` (gsettings itself on its in-memory backend: the names are taken as they
    are given); yggdrasil-conf's `the_gnome_defaults_name_the_defaults` (the override names the first of each list, and
    `glib-compile-schemas --strict` takes it against GNOME's schemas in a scratch folder); Settings'
    `use_sets_your_font_and_the_login_screens` (Use runs a stand-in ygg-theme) and
    `a_note_says_when_gtk_keeps_other_fonts_and_set_again_gives_it_the_system_font` (the page looks once a run, the note,
    Set again, the note gone, the fontconfig file untouched).
  - **Ghostty** uses its own built-in font unless its settings name one (`font-family`), so it does not follow fontconfig.
    The Code and terminals page has a **Terminals** group where Ghostty is installed: a Ghostty row saying which font it uses
    (its own, one named in its settings, or the code font) and **Use in Ghostty** when that is not the code font in use.
    Nothing is written until I press it, and choosing another code font later leaves Ghostty as it is until I press it again
    (`src/ghostty.rs`). It changes one line: Ghostty reads `~/.config/ghostty/config` and then `config.ghostty` (both when both
    are there; the older name first), and the line that names the font in use (`font-family = FAMILY`; the others are
    fall-backs, an empty value clears the list) is replaced, else a line goes at the end of the last file read
    (`config.ghostty`, made when neither is there). Every other line, the line endings, the file's permissions and a link to
    a file elsewhere (dotfiles) are kept. Ghostty reads it at its next start, or at once with Ctrl+Shift+, (reload). Proof:
    the `ghostty` module's tests (no file, replacing only the first `font-family` line with the fall-back, the bold font and
    comments kept, both files in Ghostty's order, an emptied list, a linked file, names with a line break refused) and
    `the_ghostty_row_writes_its_font_only_when_chosen` (the page driven headless: shown on the code page only, nothing
    written by showing it, one line after the button, kept when another code font is chosen). Known limitation: a font named
    in a file Ghostty's settings include (`config-file`) is not seen.
  - **VS Code** follows the code font by itself: with nothing set, its editor's font is `'Droid Sans Mono', 'monospace',
    monospace` on Linux and its terminal's is the editor's, and Labyrinth OS does not install Droid Sans Mono, so both come
    to fontconfig's `monospace`, the code font. Settings writes nothing of VS Code's; a font named in its own settings
    (`editor.fontFamily`, `terminal.integrated.fontFamily`) stays its own.
  - **A stale font cache** (found on my PC on 2026-11-18): after `pacman -S ttf-atkinson-hyperlegible` and, in the same
    second, `pacman -U` of the other five font packages, `fc-list` showed only Atkinson Hyperlegible; `fc-cache -v` said
    "/usr/share/fonts/TTF: skipping, existing cache is valid: 4 fonts". Fontconfig keeps a folder's cache while the folder's
    modification time is the same, and Arch's fontconfig 2.18.4 records it in whole seconds only (the cache's nanoseconds
    field is 0). The first transaction's hook (`fc-cache -s`) cached /usr/share/fonts/TTF with its 4 files at 21:37:31.28;
    the second put five more in at 21:37:31.72, the same second, so its hook kept the old cache, and the cache of
    /usr/share/fonts, made in that second too, did not list the new OTF folder at all. Reproduced with a scratch fontconfig
    (`FONTCONFIG_FILE`, a cache folder of its own). The fontconfig upgrade minutes earlier and the files' own times play no
    part. "Skipping, looped directory detected" is harmless (a folder reached twice). Two fixes: Labyrinth's five font
    recipes run `fc-list -q FAMILY || fc-cache -fs /usr/share/fonts` after installing (only when their font is not listed:
    about two seconds), and Settings, the first time the Fonts page opens, compares `fc-list : family` with the choices'
    files on disk (`Choice::file`, where each package puts its regular face): a font whose file is there but which is not
    listed makes it run `fc-cache -f` once (your own cache, no password; fontconfig takes the newer of the two caches) and
    read the fonts again (`fontlib::heal`). Until that is done such a font says "Looking for it…", not "Not installed".
  - **Who follows, and when:** Yggdrasil's egui apps (Settings, Minos, Agora, Calculator, Task Manager, Notes, Clipboard,
    the password box, Keyring, Player, Authenticator, Sudoku, 2048, the installer) within a second
    (`yggdrasil-ui/src/fonts.rs`: they load the fc-matched regular and monospace files over egui's own fonts, which stay behind
    them for emoji and symbols, and look at the two files' metadata once a second); the top bar and dock at once (Settings notes
    the choice in appearance.conf, which the panel watches); the lock screen at the next lock; the login screen, the colour
    picker, the boot screen's messages and Yggdrasil's own compositor at their next start; GTK, Qt and other programs when they
    start again. A variable font (one file for every weight: Atkinson Hyperlegible Next and Mono, Lexend) is set to the
    regular weight, and the bold weight for bold, everywhere (its file's default can be ExtraLight).
  - Cost (measured 2026-11-18, release build, an egui context laying out a page of text twice): egui's own fonts alone 3.8 ms
    and +4.7 MB; with the system's Noto Sans and Noto Sans Mono 13 ms (6 to 9 ms of it the fc-match calls, run side by side)
    and +7.1 MB; with Atkinson Hyperlegible Next and Mono 7.5 ms and +5.2 MB. The real bold face is loaded only by an app that
    asks for it (`fonts::want_bold`, the installer's headings): it would add about 1.4 MB to every app that never draws it.
  - **Chinese, Japanese, Korean and Arabic** (YGG-235): neither the system font nor egui's own fonts have these letters
    They come from Noto's fonts when those are installed: Noto Sans CJK
    (Noto Serif CJK when only that is), its Simplified Chinese face first and the language's own for Japanese, Korean and
    Traditional Chinese (they write some Han characters differently), and Noto Sans Arabic or Noto Naskh Arabic
    (`yggdrasil-ui/src/fonts.rs`, `Fallback`). Nothing is done for them at start: egui asks for a font only when a letter no
    font it has can draw comes up; the first letter of each script then makes one fc-match and maps the font file into memory,
    so only the pages drawn are read, and they are the page cache's, shared with other programs. eframe's `system_fonts` would
    scan every installed font at each start instead (16 ms and 12 MB here). Without the fonts the letters stay boxes.
    A font that is installed while a window is open is used at once (YGG-678): the watch that wakes the apps for a new setting
    also sees fontconfig's list in `/var/cache/fontconfig`, which the package manager has made again after every font package,
    and the scripts that had no font are then looked up once more. The panel does the same.
    Cost (measured 2026-12-02, release builds on the headless compositor drawing in software): Calculator, which draws none of
    these letters, starts as fast and holds as much memory with the fonts installed as without. Minos showing Chinese, Japanese,
    Korean and Arabic file names shows its window about 13 ms later (two fc-match calls of about 7 ms, once per run; the same
    without the fonts installed)
    and holds 2.8 MB more, all of it font pages (2.5 MB of Noto Sans CJK's 19.5 MB collection, 0.2 MB of Noto Sans Arabic),
    its own memory 0.1 MB more. Read rather than mapped, the CJK collection alone would cost every app that shows one such
    letter 19.5 MB.
  - **Arabic** is shaped (egui 0.38 shapes text with harfrust): the letters join, and a word reads right to left, alone or
    beside Latin text (a file name like ملف.txt). Two or more Arabic words in a row show in the wrong order (each word right,
    the words left to right): egui lays a line out left to right, without the Unicode bidirectional algorithm. Typing and
    selecting Arabic text were not checked. Proof for both: `fonts.rs`'s tests with a few letters of each font
    (`yggdrasil-ui/tests/fixtures`): the letters come from these fonts and are no boxes, Arabic letters take their joined
    forms and the first one is on the right, and nothing is looked up for other text, nor twice.
  - **Adding and removing fonts**, like Windows 11's Fonts page (`src/fontlib.rs`): at the top a drop area ("Drag and
    drop to install": .ttf, .otf, .ttc, .woff2, or a .zip of them) and "Browse and install fonts" (the desktop's file
    chooser, the FileChooser portal); below the system font the installed fonts as cards, each with a sample line drawn in it (on a thread of its
    own, only for the cards on screen; how high the cards are is worked out once for a text size, a width and a list), its
    name and how many styles it has, a search box above them, and on each card "···"
    with Remove for a font you added (the system's are removed with their package, not here). Your fonts go to
    `~/.local/share/fonts` (no password), then `fc-cache` for that folder. Dropping works on Wayland through yggdrasil-ui's
    `dnd.rs` (Minos's drag and drop, shared: winit has none there).
  - **Every file is checked before it is installed**, whatever it came from. It is first copied into a private folder
    (`~/.cache/yggdrasil/font-import`, 0700); Heimdall's file guard checks that copy (`heimdall-fileguard scan --json`; a .zip
    is unpacked by the guard itself, `heimdall-fileguard extract --json --only ttf,otf,ttc,woff2`, with its own limits:
    Settings never unpacks an archive); Settings reads it as a font (skrifa, Rust and memory-safe: a name, a character map,
    letters; WOFF2 by its header and fontconfig's own reading in a process of its own), 50 MB at most; and that same copy is
    what goes into the fonts folder. Refused (by the guard, or not a font): nothing is installed and the reason is shown. A
    warning: shown, with "Install anyway". A guard without `scan` and `extract` (an older Heimdall): the page says installing
    needs a newer Heimdall privacy package and takes nothing. Without the guard there is no Add fonts at all.
  - **Letters of other scripts** (YGG-678): where the operating system offers a component `east-asian-fonts`
    ([INTEGRATIONS.md](INTEGRATIONS.md), kind `packages`), a line under the system font names it, with **Install** or **Remove**:
    the component command through Agora's password box, its words in `~/.local/state/yggdrasil/fonts.log`. The name and the line
    under it are the operating system's. Not offered, there is no line.

- **Appearance > Boot screen** (`boot_page` in `src/main.rs`; the helper `/usr/lib/yggdrasil/bootscreen`, `set` through
  pkexec, in `packages/settings-helpers`): what shows while the computer starts and shuts down, through Plymouth: the
  operating system's animation, the start-up messages as text, or a picture of my own. The first choice puts Plymouth in the
  start-up image (a mkinitcpio drop-in; with NVIDIA's driver a second one adds its modules, for the kernels that have them)
  and `splash` on the kernel's command line: on GRUB in `/etc/default/grub` (the old
  file kept as `/etc/default/grub.before-bootscreen`, then grub-mkconfig); on a system that starts through systemd-boot in
  Yggdrasil's own drop-in, `/etc/cmdline.d/yggdrasil-bootscreen.conf`, which every choice writes and the rebuild
  (`mkinitcpio -P`) puts in each unified kernel image ([CONTRACTS.md](CONTRACTS.md), "systemd-boot installs"). The animation
  and the picture put `plymouth.ignore-serial-consoles` there beside `splash`: on a computer whose firmware has a serial
  console (a BMC's or Intel AMT's console redirection, a virtual machine's serial port) systemd-stub puts that console on the
  kernel's command line, and Plymouth would show its text view instead of what I picked. With the word Plymouth draws on the
  screen only, its password prompt for an encrypted disk too. The messages leave it out, so the text view also reaches the
  serial console: the choice for a computer I work through its serial console. A switch between them rewrites the drop-in,
  once Plymouth has taken the new theme. On such a system GRUB's files are not opened and grub-mkconfig is not run, even when
  the grub package left `/etc/default/grub` behind; on GRUB itself only `splash` is added, as no systemd-stub puts a console
  on the kernel's command line there. When the rebuild fails the drop-in stays for the next one, and the message says so.
  The page says "Not set up yet" until Plymouth is in the start-up image and `splash` is in the kernel options the next
  start gets. My picture shows in the middle of a black screen, and Plymouth's password prompt for an encrypted disk (one
  `*` per typed key) or a question shows under it, with one message at a time at the bottom of the screen, in white with a
  black edge so it reads on the picture as well. Setting the picture writes that theme; a picture set before keeps the
  theme it was set with, which drew no prompt, until I set the picture again or press "Apply again" (the choice in use once
  more, the start-up image rebuilt), which the picture has too now: it keeps the picture and writes the theme around it
  anew (`bootscreen set picture` with no file). Tests:
  `packages/settings-helpers/src/bootscreen/tests.rs` (`set` on a made-up GRUB system and a made-up systemd-boot one, with a
  stand-in that runs no program; the drop-in's exact words for each choice and for each switch) and `script_tests.rs` beside
  it (the picture theme's script, read as Plymouth's scanner reads it).

- **Accessibility** (`src/accessibility.rs`, near the top of the sidebar; Appearance keeps a row to it): text and control
  size, high contrast, colour filters (greyscale, protanopia, deuteranopia, tritanopia: panel.conf's `color_filter`, which the
  compositor draws every screen through at once; a line says software drawing shows none), pointer size, zoom, reduce motion, calm mode,
  "Use these at the login screen too" (the text size, high contrast and sticky, slow and bounce keys
  for the login screen, through its root helper: LOGIN_SCREEN.md), mono audio (WirePlumber's
  `node.features.audio.mono`, through `wpctl settings`; no row where the sound server has no such setting), sticky, slow and
  bounce keys and mouse keys (`sticky_keys`, `slow_keys`, `bounce_keys` and `mouse_keys` in input.conf), and rows to key repeat
  and the on-screen keyboard. What each does and what is still missing: docs/ACCESSIBILITY.md.

## The pages

- **The list** (as on a tablet): a card at the top with Default apps ("Choose which apps open your files and links", no longer in the
  sidebar; `yggdrasil-settings default` still opens it, inside Apps), Optional software and Minos (they were tabs), then a
  search field and every visible desktop entry A to Z, a card per letter. It can also be sorted by Usage (how often it was
  opened from here) or Size (its folders under ~/.config, ~/.cache, ~/.local/share, ~/.var/app). System tools (settings panels, Avahi, ...) are hidden
  unless "Show system tools" is ticked. Each row has icon-only buttons: restart, close (both only while it runs), remove
  (asks first; shows the package; the desktop's own packages are refused).
- **An app's page** (click a row, or `yggdrasil-settings apps:ID`): Network (switch; click the name too), open at login,
  status, storage with Clear cache and Clear data (the latter lists the folders and asks for the password; of Minos it leaves
  the files that still wait to go into a cloud drive, and says so), the privacy sandbox, Remove.
- **Optional software** is a row on the card at the top, its own page.
- **Cloud storage** (Personal in the sidebar; `yggdrasil-settings cloudstorage`; Minos's sidebar and its settings window open
  it): every cloud drive as a row with its kind, its folder and its state ("Connected", "Not connected", an error) and an (i), as
  the Wi-Fi list has. The row or its (i) opens the drive's own page (the header shows "Cloud storage › its name"): its kind, its
  folder with Open in Minos, its state (with the reason, when files keep it off), Connect / Disconnect and "Connect at sign-in" (rclone
  remotes), and Remove (asks first, and says how many files are not in the cloud yet and where they go; removes the rclone sign-in
  and the mount service, never files in the cloud). Each drive is changed by itself: its page and the list say what is under way,
  and meanwhile the other drives and Add can be used. A mount that is under way can be stopped there. In Minos's sidebar a mounted
  drive shows how full it is as its row's bar (red past 90%), and its hover text says "5.0 GB used of 15.0 GB" (YGG-182). That figure
  is `rclone about REMOTE: --json`, asked on a thread of its own at most every five minutes a drive and never on a frame. A
  service without quotas shows only what is used, and no bar. **Add a cloud drive…**: "Provider" is a drop-down of
  Proton Drive, Google Drive, OneDrive, Dropbox, Box, WebDAV / Nextcloud, S3, an existing rclone remote, or a folder a sync app
  keeps. The sign-in is the provider's own through rclone: the browser for Google Drive, OneDrive, Dropbox and Box (what rclone
  prints is shown on the page), rclone's own questions in a terminal for the others. The folder for a new drive is looked at on a
  thread, so one on a network share that does not answer holds up nothing. Without rclone the page says so and shows
  the install command (an offer); the providers, rclone's remotes and the Connection group are not there, so the drop-down has a sync
  app's folder alone. The drives appear in Minos under Cloud storage. Code: `src/clouddrives_ui.rs` and packages/clouddrives
  ([README](../packages/clouddrives/README.md)).
- **Free up space** (General > Storage; `yggdrasil-settings storage:cleanup`): what can go and how much room it takes, in three
  groups, each kind a row with a tick, its size and View or Choose. **Quick cleanup** is what programs make again by themselves:
  browser and app caches and picture previews, ticked from the start, and game shaders, not ticked ("Games may stutter the first
  time you play them again"). **Your choice** is never ticked from the start, and its lists have a tick for each thing. View shows the
  caches app by app, and opens a folder in Minos. A kind with nothing in it is not there.

    | Your choice | What is listed | How it goes |
    | --- | --- | --- |
    | Trash | what lies in it | deleted |
    | Build folders | what a project's tools make again, with nothing changed in it for 7 days: Cargo's and Maven's `target`, CMake's folders, `node_modules` beside a lock file, a Python project's `.venv` | deleted |
    | Old downloads | files and folders in Downloads with nothing changed in them for 90 days, but no hidden files and no links | to the trash |
    | Large old files | files over 1 GB that did not change for 90 days; disk images and virtual machines' disks after 7 days | to the trash |
    | Duplicate files | files from 1 MB up in Documents, Pictures, Downloads and my other own folders whose content is there twice, byte for byte | to the trash; one of each stays |

  - **A build folder that something is started from stays**: one that the app menu, sign-in, the desktop, a link or a script in
    `~/.local/bin`, a service of mine, a shortcut or the shell's start files name, and one that a running program uses.
  - **What belongs to a program is left out**, however big it is: hidden folders, games and other programs with their libraries beside
    them, Steam's library, Wine's folders, and a virtual machine's disk that another disk is built on. A file that is open in a
    program is left out too.
  - **Of two equal files** the one stays that looks like the first: not the one in Downloads or on the desktop, not "photo (1).jpg", not
    the later one. It is looked at again before the other goes. Copies that share their room on the disk, as btrfs makes them, are
    not listed, as nothing would be gained. In a project files may be there twice, so those are not listed either.
  - **System files** belong to the administrator: their sizes are shown like the others', and Clean up asks for the password once for
    all that are ticked, before anything goes. Without the password they stay, and the rest goes on.

    | Kind | What goes | Ticked |
    | --- | --- | --- |
    | Old packages | pacman's downloaded packages of which a newer one is there too (`paccache`); not while an update runs | yes |
    | Old logs | the journal's closed files whose last line is older than 14 days | yes |
    | Crash reports | the core files systemd keeps of programs that crashed, mine and the system's | yes |
    | Current packages | the other downloaded packages, and the old ones with them. Going back to one, or installing it again, then needs the internet | no |
    | Old restore points | those the system made by itself, through snapper, so that the boot menu follows. These stay: the newest five, the newest five from before a change of the packages, the one that Undo the last update goes back to, my own, and the one that is running. Their size is not shown: btrfs knows it only after a long count | no |

    A small helper removes them (`/usr/lib/yggdrasil/cleanup`, packages/cleanup). It takes the kinds by a fixed word each and never
    a path, and finds again by itself what goes. Old packages need `pacman-contrib`, restore points `snapper`; without them those
    rows are not there. When snapper does not show me its list, the page says so.
  - **Past cleanups** at the end of the page: the day, what was freed and the kinds, never a file's name. The last 50 are kept in
    `~/.local/state/yggdrasil/cleanups`, readable only by me; the last five are shown.
  - **An app that is open is left out and named**: when the page counts, when its window comes to the front again, and once more
    right before its cache goes. An app counts as open when a systemd scope of its own runs or a program of its name does, also
    one that goes under another name (`npm install x`, `python3 -m pip`).
  - **The bar at the bottom** says what is gained. What goes to the trash is not part of that: its room comes back when the trash
    is emptied. Clean up asks first, with every app and file by name, and only what is in that list goes. A
    file or a build folder that changed since it was shown stays. In the trash a thing goes also when something in it changed since, but another
    thing that got its name stays. An app's cache goes as it is when its turn comes. Then the page says what was freed, how many
    things were moved to the trash, what was left out, and what could not be removed and why.
  - **A tick is for one thing**, not for its name: another thing that gets the name is not ticked. A cleaning takes all ticks of
    Your choice away.
  - **Counting** runs in the background at the lowest priority, waits while a game runs ([GAME_TIME.md](GAME_TIME.md)) and ends
    when the page is left. A cleaning that was confirmed goes on when the page is left, and its result is there when the page is
    opened again. Settings has to stay open until it is done: closing the window ends the cleaning half way. Sizes are what the
    disk gives back: blocks, and a file with several names counts once, and only when all its names go. When its names are in
    several things of one list, each of these is "at least" its size, and with all of them ticked the sum is known.
  - **What may go is a fixed list** in the program (packages/cleanup, `src/apps.rs`), of installed apps only. Where an app keeps
    other things beside its cache, only the cache's own folders are in it: VS Code's settings stay, as do yay's list of the
    commits its `-git` packages were built from, and the history (`.git`) of yay's and paru's clones with your own commits to a
    PKGBUILD. Spotify is not in the list: songs downloaded for offline listening may be in its cache folder. Links are never
    followed and other drives never entered: a cache folder that is a link, lies outside the home folder or may not be read is left
    alone, and the page says so. So is one that is not only a cache: when a variable such as `XDG_CACHE_HOME` points at the
    settings, at apps' data or at your own files, also by another path of the same folder, and when there is a file of a browser
    profile at its top or up to two folders deep in it. When `user-dirs.dirs`, which says where your own folders are, is there and
    cannot be read, or has a line that is not understood, `~/.cache` is the only cache folder that counts, and old downloads are
    not looked for.
  - **yay and paru** fetch and build a package's folder again, but not what I put there by hand: a source file beside a PKGBUILD,
    or a change to it that was not committed, goes with the rest.
  - The trash is emptied by the code Minos uses (packages/trash), and what goes to it from here can be put back in Minos, under its
    whole name too when that was too long for the trash.
  - Code: `src/cleanup_ui.rs` and packages/cleanup ([README](../packages/cleanup/README.md)).
- **Storage analyzer** (a row under each drive in General > Storage; `yggdrasil-settings storage:map` for the system's own drive):
  the drive as a picture in which each folder and file has a block as large as the room it takes, and a big folder shows faintly
  what is in it. A click on a folder's block goes into it, Back goes up again. Under the picture the same things are listed by
  name, for the keyboard and for screen readers, and on the drive's first level the kinds of files that take the most. Show in
  Files opens the folder in Minos. Nothing is changed here.
  - **Counting** starts when the page is opened, at the lowest priority, waits while a game runs and ends when the page is left;
    the finished picture stays while Storage is open, and Count again makes it anew. On my computer 315,000 files took about a
    second and 3 MB of memory.
  - Links are not followed and no other drive is entered. A file with several names counts once, and so does what is mounted in a
    second place. Restore points are not counted: they share most of what they hold with the system.
  - "Not counted" is what the drive has in use beyond what was found: folders that belong to the system or to somebody else, the
    restore points' own share and the file system's own room.
  - Things under 1 MB have no block, and a folder shows its biggest 40; the rest is "Smaller items".
  - Code: `src/drivemap_ui.rs`, and `src/map.rs` in packages/cleanup.
- **Developer options** (About: click the logo five times while holding the ` key): adds "Any connection / Ethernet only /
  Wi-Fi only" next to an app's network switch, and the selected power mode's CPU and graphics-card limits under Power. Stored as
  `developer = yes` in ~/.config/yggdrasil/panel.conf.

- **Displays** (laid out like Windows 11's): with two or more displays attached (a disconnected one counts), a box at the
  top shows each display to scale, numbered by connector (1, 2, 3). Drag one to arrange them: it lands edge to edge with the
  others, lined up when it is near, and a display left apart moves back in. The places are written to
  `~/.config/yggdrasil/monitors.lua` when it is let go, with the main display at 0,0. Click a display to select it (accent
  colour); only its settings show below: resolution, refresh rate and scale, orientation, a variable refresh rate where the
  display has one (as the desktop sets it, full-screen games, always or off), "Make this my main display" ([PANEL.md](PANEL.md),
  "The main display"), the tiling switch, and the mode: Extend (the default), Duplicate (the same picture as another display,
  whole and in the middle; it is no desktop of its own meanwhile, and becomes one again when that display is off or unplugged)
  or Disconnect (`disabled = true` in monitors.lua). A disconnected display stays in the box, smaller and grey, with Connect
  among its settings; the last display showing the desktop cannot be disconnected. A change of resolution, refresh rate,
  orientation or mode asks "Keep these display settings?" and is put back after 15 s unless kept; a thread of Settings' own
  waits for the answer, so the change is put back even when Settings is on the screen that went black. **Identify** has the
  panel show each display's number large in its middle for 3 s. With one display there is no box: its settings show at once,
  without Disconnect. While a display is scaled above 100%, **Older apps (X11)** has a switch for how those are drawn: sharply, at
  the display's own resolution (as it comes), or enlarged with the desktop, all in their usual size but soft (`stretch = true` in
  xwayland.conf, [COMPOSITOR.md](COMPOSITOR.md)); it holds at once, though a program that is open may have to be
  opened again to get its right size. **Drawing** has a switch for Yggdrasil's own apps: drawn by the processor instead of the graphics
  card (`drawing = software` in appearance.conf), for a driver whose windows stay empty or flicker. It counts for apps opened from then
  on. Where no window opens at all, an app starts itself once more that way without being asked (`yggdrasil-ui`'s `drawing.rs`; the
  box of a waiting restart does not, as it has read its question by then), and a computer without a graphics card needs no switch:
  Mesa draws on the processor there. On a 2-in-1, Lock rotation and the on-screen keyboard's switch ([LAPTOP.md](LAPTOP.md)). HDR is not
  offered. Dragging is unit-tested (`displays.rs`: the snapping, the joining up, the main display at 0,0).
- **Games** (`yggdrasil-settings games`): the graphics cards a game can draw on, fixes for particular games, and frame generation.
  "Win key opens the start menu" (panel.conf's `start_over_fullscreen`, on at first): off, the key on its own does nothing while a
  full-screen window has the keyboard, and its shortcuts still work.
  - Every card, with what it does: which one shows the screen, which one the computer started on, its driver. Read by
    `yggdrasil-gpu-run list --json` (packages/settings-helpers, Rust, installed as /usr/bin/yggdrasil-gpu-run), the same code that later starts
    the game, so the numbers on the page are the numbers it takes.
  - With two or more cards each has **Copy launch option**: `yggdrasil-gpu-run 2 %command%` in a game's Steam launch options runs
    it on card 2. For an NVIDIA card (its own driver) that is PRIME render offload and `__VK_LAYER_NV_optimus=NVIDIA_only`; for
    AMD or Intel (Mesa) `DRI_PRIME=pci-...` and `MESA_VK_DEVICE_SELECT`, hiding an NVIDIA card with `non_NVIDIA_only`; for every
    card `DXVK_FILTER_DEVICE_NAME` and `VKD3D_FILTER_DEVICE_NAME` (Proton's DirectX translation) when vulkaninfo names it. The
    picture still reaches the screen through the card the monitor is plugged into (the drivers copy it across). Tested against
    a pretend two-card /sys (an RTX 2070 with an Arc B580); not on a real second card.
  - **Game fixes**: per-game fixes for installed Steam games, each with Apply / Undo. `helpers/game-fix`
    (/usr/lib/yggdrasil/game-fix) applies the catalogue `data/game-fixes.json` (/usr/share/yggdrasil/game-fixes.json): per game,
    settings files ("Key = value", ini, or the prefs file of a Unity game's Linux build) and the values to set, which can be the screen's size ({width}, {height}: the
    largest monitor, from the compositor through yggdrasil-wm, or xrandr). A file is backed up before its first change (FILE.yggdrasil-backup), or marked
    as made (FILE.yggdrasil-created, from a template in the game's folder or lines in the catalogue); Undo restores it (in a
    Unity game's file, which may hold the player's progress too, only the values that the fix had set). A game
    Proton has not started yet shows "Start the game once first". No administrator rights. The fixes: **Plague Inc: Evolved** (YGG-222: its Linux version
    started in a window of 1024x768 the first time; full screen at the screen's size, also when the fix comes before the first start), **Dead Space 2**
    (its menu never offers 21:9; settings.txt at the screen's size, V-Sync off: true 21:9 tried at 3440x1440) and
    **Fallout 4** (the settings files its launcher would make, from its templates, at the screen's size, borderless; the
    world fills 21:9 (confirmed in play), the HUD stays 16:9 and stretched; and a launch option that starts the game without Bethesda's launcher, which kept the keyboard
    once the game was up: tried by hand, keys work; also 60 frames a second: the game's own
    vsync ran it at a whole fraction of the screen's rate, 48 on my 144 Hz screen, because its physics break above 60, so the
    fix switches that vsync off (`iPresentInterval=0` in both files) and its launch option caps the game at 60 through DXVK,
    `env DXVK_FRAME_RATE=60 ...`). A fix's `launch` is offered with Copy launch option (with
    `kairos` in front when frame generation is installed); Steam keeps launch options to itself, so it is copied,
    not written. Tests: `packages/settings-helpers/src/gamefix/tests.rs`. Patches to games' code come per game.
  - **Frame generation (preview)**, Kairos, Labyrinth's own (from Agora): every installed Steam game (from the
    appmanifests in all Steam libraries; Proton and Steam's runtimes left out) with Off / 2x / 3x / 4x, saved at once to
    `~/.config/kairos/games.conf` (`<app id> <off|2|3|4>`; the old `~/.config/labyrinth-framegen/games.conf` is read until the first
    change). The game needs `kairos %command%` (the old `labyrinth-framegen %command%` still works) in its
    Steam launch options once (Copy launch option); the launcher reads the choice when the game starts. Without Steam the
    group is not there (without Kairos it is Get it in Agora, an offer).
  - **Lossless Scaling frame generation (lsfg-vk):** whether lsfg-vk is installed (its Vulkan layer; Get it in Agora otherwise, where
    Labyrinth's catalog has it as "Frame generation", from the AUR's source recipe), whether Lossless Scaling is installed in
    any Steam library (it supplies the frame generation; Open in Steam otherwise; without Steam the row is not there), and
    "Choose games", which opens lsfg-vk's own
    window. lsfg-vk is not part of the desktop: its licence (CC BY-NC-ND 4.0) forbids changing it and commercial use.
  - **On a second card (experimental):** Lossless Scaling's dual-card mode (the game on one card, the extra frames on another) is
    not in lsfg-vk ("will be available in future releases"), and its licence forbids a changed copy. So it is built from
    unchanged parts: `yggdrasil-gpu-run N --frames-on M [--multiplier X] %command%` runs the game on card N inside gamescope
    (SDL backend: it presents through a Vulkan swapchain) on card M, switches lsfg-vk on for gamescope alone (`LSFGVK_ENV=1`,
    `LSFGVK_MULTIPLIER`) and off in the game (`DISABLE_LSFGVK=1`, gamescope's card variables taken away). The extra frames are
    made on card M from gamescope's output. Once lsfg-vk and Lossless Scaling are there (before that the row is not), with two
    cards the page offers it with Copy launch option: the frames on the card the monitor is plugged into, the game on the other.
    Checked on one card: gamescope's SDL output loads implicit Vulkan layers (Mesa's device-select was inserted)
    and presents through vkCreateSwapchainKHR / vkQueuePresentKHR, where lsfg-vk works. (MangoHud cannot show this: it skips
    any process named gamescope.) Not run with lsfg-vk and Lossless Scaling, nor on two real cards. Costs a little input
    latency, as on Windows.

  ![Settings > Games](../assets/screenshots/settings-games.png)

- **Peripherals** (`yggdrasil-settings peripherals`, `mouse`, `keyboard`, `lighting`): the mouse and the keyboard,
  each on its own page, with the DPI and polling rate of the devices that have them, and Lighting for their lights. It took
  the old Keyboard page's place in the sidebar; `yggdrasil-settings keyboard:shortcuts` and `shortcuts` still open the
  shortcut list.
  - **Device software**: what this computer's devices ask for that is not installed, as the sign-in offer
    finds it (`/usr/lib/yggdrasil/device-offers --json`, packages/device-offers, in Agora's package), with Install, and Ask again for the ones answered
    "Don't ask again". Shown only when there is something; nothing is installed without the click.
  - **Mouse:** pointer speed, mouse acceleration (adaptive, or flat as most games want), scroll speed, natural scrolling and
    which side the main button is on, for every mouse, and under "Individual mice" for one mouse alone (its switch gives it settings
    of its own, starting from everyone's). Find my mouse moved here from Keyboard. With a touchpad there is also "Open the start menu
    with three fingers" (panel.conf's `start_swipe`, on at first): three fingers up open it, three down close it.
  - **Keyboard:** repeat delay and rate with a box to try them, **Num Lock at sign-in** (On, the default; Off; Remember, the
    state it was left in; also handed to the login screen, [LOGIN_SCREEN.md](LOGIN_SCREEN.md); `numlock` in `~/.config/yggdrasil/input.conf`, taken when the desktop starts: the compositor sets the
    lock and every keyboard's light, also one plugged in later, and Remember keeps the state in the file `numlock` of the
    account's state folder each time the key changes it), the layout and its variant (the system's, for every account and
    the login screen from its next start: `localectl set-x11-keymap`, which asks for the password, then the running session
    at once), and
    "Keyboard and mouse lights off while dimmed", moved here from Power (the same `lights_off` in
    `~/.config/yggdrasil/idle.conf`). Below them Shortcuts, Spelling and languages, and the Color Picker, as before.
  - **Keyboard > Remapped keys:** Caps Lock as Ctrl or Esc, for instance, or a key that does nothing. The key is
    pressed (any but Fn, which most keyboards do not report), and what it acts as is pressed too or chosen from a list. It holds
    at once, for every keyboard, in programs, shortcuts and on the lock screen; the login screen has the keys as they are, and
    so does the on-screen keyboard. Two keys set to act as each other change places. Kept in `input.conf` by the kernel's
    numbers of the keys (`key.58 = 29`; 0 does nothing). `src/acting_ui.rs`, `packages/wm/src/acting.rs`.
  - **Keyboard > Shortcuts:** every shortcut of the desktop with its keys, in groups and with a search. A click on the keys asks
    for new ones: press them, and they hold at once. Meanwhile the compositor hands the keys to Settings and starts nothing with
    them (its control socket's `next-keys`, which answers only the program whose window has the keyboard), so Win + Q can be
    recorded without closing the window. Keys that type or move (a letter, Shift + a letter, Enter) are not taken; keys that
    another shortcut has, or that most programs use themselves (Ctrl + a letter), only after a second look at what that would
    mean. A shortcut can be turned off, get its old keys back, or be made for an app or a command of my own, and all can go
    back to the built-in ones. Shortcuts with the mouse are listed and stay as they are. Everything is written to
    `~/.config/yggdrasil/shortcuts.conf`, one line for each change (`Super+e = none`, `Super+y = exec minos  # Files`): other
    lines and comments in it stay, and a shortcut that is as it was built in leaves no line. `src/shortcuts_ui.rs`.

    ![Settings > Peripherals > Keyboard > Shortcuts, waiting for new keys](../assets/screenshots/settings-shortcuts-keys.png)

  - **Lighting**: the colour and effect of keyboard and mouse lights, which took the lighting rows off each
    Razer device's card. **Match the desktop's colour** (on by default) gives the lights the accent colour from Appearance,
    and they follow it when it changes; off, a colour of my own: a picker (a saturation and brightness square with a hue
    slider), a field that takes a code as people write them (`#7c54d6`, `7c54d6`, `#f80`, `124,84,214`, `rgb(124 84 214)`,
    `hsl(258 62% 59%)`) and the colours in use (the last few chosen and what the devices show now) to click. **Effect**: off,
    one colour, spectrum, breathing, wave (with its direction), and a keyboard's own: reactive (a key lights when pressed)
    and stars, each with a speed, and ripple (a ring from the key pressed; drawn by OpenRazer's daemon); flame,
    which no device has: the lighting service draws it, 15 frames a second while it is chosen, on every device that takes a
    whole frame, and draws stars and breathing the same way on a mouse that lacks them; the row says which device it draws
    for; and a brightness. A
    device by itself is offered the effects it has; with every device together all are offered, and the row names the
    devices that show the nearest they have instead (one colour on a mouse for reactive). **Colours**: breathing
    and stars in one colour, two (a breath in each by turns; each star in one of them) or random ones, and a ripple in one
    or random ones, where the device has that form (my keyboard has all of them); with two, a second picker under the first.
    While the lights follow the desktop the first colour is the accent and the second is my own. A device that has the effect
    in one colour only shows it in the first, and the row names it. **All devices together** (on by default) is one choice for
    every light; off, each device has its own. A change is sent to the devices once the picker has come to rest, and saved
    in `~/.config/yggdrasil/lighting.conf` (its form: `packages/yggdrasil-conf/src/lighting.rs`), which the lighting service
    ([packages/lights](../packages/lights/README.md)) shows again at every sign-in and on a device that is plugged in. With no
    device attached the page says so and keeps the choice.
  - **Where the settings go:** `~/.config/yggdrasil/input.conf` (its form is in `packages/wm/src/input.rs`), which the
    compositor reads at every start, when the file changes and on a reload (`packages/compositor/src/input.rs`), so they
    survive restarts. Settings saves the file and asks the running compositor through yggdrasil-wm to read it again, so a
    change shows at once. A mouse's settings are given to its other parts too (the compositor lists a mouse's extra buttons
    as NAME-1, NAME-2, ...).
  - **Razer** (when OpenRazer is installed): each device from OpenRazer's daemon on the session bus (`org.razer`), what it
    offers read from its introspection: the battery, a mouse's DPI (in steps of 50, up to its own maximum) and polling rate, and
    every lighting zone (the whole device, logo, scroll wheel, backlight, left and right) with its brightness, its effect (off,
    one colour, spectrum, breathing, wave: only those the device has) and its colour. Keyboards and keypads are on the Keyboard
    page, mice and mouse mats on the Mouse page, anything else on Peripherals itself. Every call has a 2-second limit and runs
    off the window's thread; a colour is sent once it has stayed put for 0.4 s; the daemon is never started by asking (a row
    offers "Start" when it is installed but not running). `src/razer.rs`.
  - **Other makers:** a row that opens Solaar (Logitech), ckb-next (Corsair) or Piper when installed, for what the page does not do yet (receivers, macros, button mapping). No lighting app is offered: lighting is set on this page;
    with none of them and no OpenRazer, one line points to Agora > Play > Gaming gear.
  - **Tests:** the OpenRazer client against a made-up daemon on a peer-to-peer D-Bus socket pair (devices, zones and effects
    from introspection, every change reaching the right method, a daemon that hangs giving up at the time limit); the
    input.conf form and its writer (temporary folders only; `packages/wm`); the compositor taking the file at its start and
    when Settings applies it (`packages/compositor/tests/input.rs`, headless). The screenshots are made-up devices
    (`tests/fixtures/peripherals.json`) on Yggdrasil's headless compositor.
  - **Cost** (release build on the headless compositor, Mesa's software renderer, three runs each, before and after): the
    window shows after 0.154-0.174 s and 0.164 s; idle 0.9-1.1% and 0.9-1.0% of a core on the Keyboard page; 148-149 MB and
    151 MB resident (115-116 MB and 117-118 MB proportional), the extra being the layout list and the bigger page. The program
    is 0.6 MB larger. No new libraries (zbus was there for Wi-Fi).

  ![Settings > Peripherals > Mouse](../assets/screenshots/settings-peripherals-mouse.png)
  ![Settings > Peripherals > Mouse, a Razer mouse](../assets/screenshots/settings-peripherals-razer.png)
  ![Settings > Peripherals > Keyboard](../assets/screenshots/settings-peripherals-keyboard.png)

## Every page

Each page of the sidebar on a made-up computer (`scripts/screenshots.sh`, the README's "Making them again"; the fixtures are in
`packages/settings/tests/fixtures`: `system.json` for a desktop, `laptop.json` for a laptop). Developer options, shown under
About only when switched on, have no picture.

| Page | |
| --- | --- |
| **Accessibility**: text and pointer size, high contrast, colour filters, zoom, reduce motion, calm mode, mono audio, sticky, slow, bounce and mouse keys. | ![Settings > Accessibility](../assets/screenshots/settings-accessibility.png) |
| **General**: the page Settings opens on. | ![Settings > General](../assets/screenshots/settings-general.png) |
| **General > Software update**: 6 made-up updates, More options (`system.json`). | ![Settings > General > Software update](../assets/screenshots/settings-software-update.png) |
| **General > Software update > Available updates**: grouped, with versions, sizes and repositories. | ![Settings > Software update > Available updates](../assets/screenshots/settings-software-update-available.png) |
| **General > Software update > Update history**: pacman's log (made up), one transaction open. | ![Settings > Software update > Update history](../assets/screenshots/settings-software-update-history.png) |
| **General > Storage**: each disk's use (`system.json`'s made-up disks). | ![Settings > General > Storage](../assets/screenshots/settings-storage.png) |
| **General > Storage > Free up space**: what can go, with its size; an open app is left out (`system.json`'s made-up list). | ![Settings > General > Storage > Free up space](../assets/screenshots/settings-storage-cleanup.png) |
| **General > Storage > Free up space > Large old files**: each file is ticked on its own. | ![Settings > Free up space, large old files](../assets/screenshots/settings-storage-cleanup-big.png) |
| **General > Storage > Free up space**, further down: the system files, which ask for the password, and past cleanups. | ![Settings > Free up space, the system files](../assets/screenshots/settings-storage-cleanup-system.png) |
| **General > Storage > Free up space, Clean up**: the question, with everything that goes. | ![Settings > Free up space, the question](../assets/screenshots/settings-storage-cleanup-ask.png) |
| **General > Language & region**: the system's language, a separate region for dates and times. | ![Settings > General > Language & region](../assets/screenshots/settings-language.png) |
| **General > Weather** (only with the weather installed): whether it follows this computer's location, the place, the units, official warnings, and the Kp index in the top bar. | ![Settings > General > Weather](../assets/screenshots/settings-weather.png) |
| **Wi-Fi & network**: the network in use, Known networks and Other networks (`wifi.json`). | ![Settings > Wi-Fi & network](../assets/screenshots/settings-network.png) |
| **Wi-Fi & network, further down**: Previously connected networks, Several connections at once, Connect before sign-in. | ![Settings > Wi-Fi & network, Connect before sign-in](../assets/screenshots/settings-network-before-signin.png) |
| **Wi-Fi & network > a network**: the Heimdall group, with the discoverable switch and "Network type", and the switch for updates that wait on untrusted networks (`wifi.json`). | ![Settings > Wi-Fi & network > Lantern Hall](../assets/screenshots/settings-network-heimdall.png) |
| **Bluetooth**: My devices (Connected / Not connected, an (i) each), Other devices found nearby, a game controller. | ![Settings > Bluetooth](../assets/screenshots/settings-bluetooth.png) |
| **VPN**: a VPN and a WireGuard connection, Tailscale. | ![Settings > VPN](../assets/screenshots/settings-vpn.png) |
| **VPN > Add VPN configuration**: WireGuard from a file or pasted. | ![Settings > VPN > Add VPN configuration](../assets/screenshots/settings-vpn-add.png) |
| **Displays**: three displays attached, one disconnected; the arrangement box with the main display (1) selected, its settings below. | ![Settings > Displays](../assets/screenshots/settings-displays.png) |
| **Displays, a disconnected display selected**: grey and smaller in the box, Connect among its settings. | ![Settings > Displays, a disconnected display](../assets/screenshots/settings-displays-connect.png) |
| **Displays, one display** (`displays-single.json`): its settings at once, no box, no Disconnect. | ![Settings > Displays, one display](../assets/screenshots/settings-displays-single.png) |
| **Sound**: the output with its volume, and a row to Microphone. | ![Settings > Sound](../assets/screenshots/settings-sound.png) |
| **Peripherals > Mouse**: every mouse, or one by one (`peripherals.json`). | ![Settings > Peripherals > Mouse](../assets/screenshots/settings-peripherals-mouse.png) |
| **Peripherals > Mouse, a Razer mouse**: OpenRazer's battery, DPI and polling rate. | ![Settings > Peripherals > Mouse, a Razer mouse](../assets/screenshots/settings-peripherals-razer.png) |
| **Peripherals > Keyboard**: key repeat, Num Lock at sign-in, the layout, the lights while dimmed. | ![Settings > Peripherals > Keyboard](../assets/screenshots/settings-peripherals-keyboard.png) |
| **Peripherals > Lighting**: the lights follow the desktop's colour, one choice for every device. | ![Settings > Peripherals > Lighting](../assets/screenshots/settings-peripherals-lighting.png) |
| **Peripherals > Lighting, a colour of my own**: each device by itself, with the picker, the code field and the colours in use (the red line is the fixture's: nothing is sent). | ![Settings > Peripherals > Lighting, a colour of my own](../assets/screenshots/settings-peripherals-lighting-colour.png) |
| **Peripherals > Lighting, an effect of the keyboard's own**: Reactive with its speed, and which device shows something else. | ![Settings > Peripherals > Lighting, Reactive](../assets/screenshots/settings-peripherals-lighting-effect.png) |
| **Peripherals > Camera**: the default camera and its preview (`system.json`; ffmpeg's test picture stands in for a camera). | ![Settings > Peripherals > Camera](../assets/screenshots/settings-camera.png) |
| **Peripherals > Microphone**: the input device, its level, volume and mute (a made-up level). | ![Settings > Peripherals > Microphone](../assets/screenshots/settings-microphone.png) |
| **Printers** (only with CUPS installed): two printers, their ink and toner. | ![Settings > Printers](../assets/screenshots/settings-printers.png) |
| **Power, a desktop**: the power mode, Cooling and the idle timers (no battery). | ![Settings > Power, a desktop](../assets/screenshots/settings-power.png) |
| **Power, a laptop**: a row to Battery, the fan the firmware runs, the mode for each power source (`laptop.json`). | ![Settings > Power, a laptop](../assets/screenshots/settings-power-laptop.png) |
| **Battery** (`laptop.json`): the charge, the last ten days, the apps' share, health and the charge limit. | ![Settings > Battery](../assets/screenshots/settings-battery.png) |
| **Power > Cooling**: a fan controller's pump and fans, each with its speed now. | ![Settings > Power > Cooling](../assets/screenshots/settings-cooling.png) |
| **Power > Cooling, a fan's curves**: the processor's curve, dragged point by point. | ![Settings > Power > Cooling, a fan's curves](../assets/screenshots/settings-cooling-curves.png) |
| **Appearance**: light or dark, the accent (one of those offered, or a colour of my own with the picker), the layout (macOS-style chosen), the pages inside it, a row to Accessibility. | ![Settings > Appearance](../assets/screenshots/settings-appearance.png) |
| **Appearance › Top bar and dock** (the macOS-style layout): the Dock, the Top bar, their add-ons. | ![Settings > Appearance > Top bar and dock](../assets/screenshots/settings-appearance-dock.png) |
| **Appearance › Taskbar** (the Windows-style layout, the taskbar at the bottom of the picture): its edge, alignment, lock, auto-hide and background, then its add-ons. | ![Settings > Appearance > Taskbar](../assets/screenshots/settings-appearance-taskbar-windows.png) |
| **Appearance > Fonts**: adding fonts first (here waiting for a newer Heimdall), then the system font's two rows, each in its own letters, then the installed fonts. | ![Settings > Appearance > Fonts](../assets/screenshots/settings-font.png) |
| **Appearance › Fonts › Text**: the fonts for text, each with a line in it, and Use (for you and the login screen). | ![Settings > Appearance > Fonts > Text](../assets/screenshots/settings-font-text.png) |
| **Appearance › Fonts › Code and terminals**: the same for terminals and code. | ![Settings > Appearance > Fonts > Code and terminals](../assets/screenshots/settings-font-code.png) |
| **Appearance > Fonts**, further down: the installed fonts as cards, each with a sample, and the search box. | ![Settings > Appearance > Fonts, the installed fonts](../assets/screenshots/settings-fonts-installed.png) |
| **Appearance > Wallpaper**: the lock screen and the desktop previewed side by side, the wallpapers below (the one in use marked), then the folders and the slideshow. | ![Settings > Appearance > Wallpaper](../assets/screenshots/settings-wallpaper.png) |
| **Appearance > Lock screen**: the designs with their previews. | ![Settings > Appearance > Lock screen](../assets/screenshots/settings-lock-screen-designs.png) |
| **Cloud storage**: the cloud drives Minos lists, each with its state and an (i) to its own page (`system.json`'s made-up drives). | ![Settings > Cloud storage](../assets/screenshots/settings-cloud-drives.png) |
| **Cloud storage, a drive's page** (its (i)): type, folder, status, Connect / Disconnect, Connect at sign-in, Remove. | ![Settings > Cloud storage > a drive](../assets/screenshots/settings-cloud-drive-page.png) |
| **Cloud storage, adding one**: the provider (a drop-down), the name and the folder on this computer. | ![Settings > Cloud storage, adding a drive](../assets/screenshots/settings-cloud-drives-add.png) |
| **Apps**: Default apps and Optional software on a card at the top, then every installed app A to Z under its letter, with a search. | ![Settings > Apps](../assets/screenshots/settings-apps-list.png) |
| **Apps > Default apps**: what opens each kind of file. | ![Settings > Apps > Default apps](../assets/screenshots/settings-default-apps.png) |
| **Games**: graphics cards, game fixes, frame generation per game. | ![Settings > Games](../assets/screenshots/settings-games.png) |
| **Security**: the security monitor, the sign-in activity, the distress password, Limbo, the private microphone, Heimdall's blocking of remote access tools. | ![Settings > Security](../assets/screenshots/settings-security.png) |
| **Security > Privacy**: the private microphone and the privacy pack's four switches. | ![Settings > Security > Privacy](../assets/screenshots/settings-security-privacy.png) |
| **Security > Distress password**: it opens only after your account password. | ![Settings > Security > Distress password](../assets/screenshots/settings-distress-open.png) |
| **Security > Distress password, the settings**: the password, and how many times within how long. | ![Settings > Security > Distress password, the settings](../assets/screenshots/settings-distress.png) |
| **Security > Distress password, what it does**: when it is entered, and what else happens, which asks for your password again to be saved. | ![Settings > Security > Distress password, what it does](../assets/screenshots/settings-distress-sections.png) |
| **Security > Distress password, saving it**: the warning, and your password once more. | ![Settings > Security > Distress password, saving it](../assets/screenshots/settings-distress-warning.png) |
| **Firewall** (only with ufw installed): on or off. | ![Settings > Firewall](../assets/screenshots/settings-firewall.png) |
| **Sarina** (under System): the operating system's assistant, from its integration. | ![Settings > Sarina](../assets/screenshots/settings-assistant.png) |
| **Users**: two accounts, the keyring. | ![Settings > Users](../assets/screenshots/settings-users.png) |
| **Tools** (under System): the system's tools in one place, as Windows Tools has them (Task Manager, Event Viewer), each listed only when it is installed and opened in a window of its own. | ![Settings > Tools](../assets/screenshots/settings-tools.png) |
| **Restore points** (only with Snapper set up for the system disk): Snapper's restore points, and how to go back to one. **Restart into…** is beside those that the operating system can start at the next start and only then, to look at one before going back to it. | ![Settings > Restore points](../assets/screenshots/settings-restore.png) |
| **Restore points, the question before it**: which one comes up, what will be gone afterwards, and what is kept. | ![Settings > Restore points, Restart into](../assets/screenshots/settings-restore-once.png) |
| **Date & time**: the time zone, set automatically or by hand: click your part of the map, or search the short list (about 80 friendly zones by UTC offset). | ![Settings > Date & time](../assets/screenshots/settings-date-time.png) |
| **Date & time, light style**: the chosen zone in the highlight colour, orange unless the OS's branding names another. | ![Settings > Date & time, light](../assets/screenshots/settings-date-time-light.png) |
| **About**: the operating system, the computer and its parts. | ![Settings > About](../assets/screenshots/settings-about.png) |

## How it works

- **Nothing drawn while nothing changes** (`src/refresh.rs`): egui draws a whole new picture each time the window wakes, and on
  a compositor that draws with the GPU each picture is a buffer to compose. So the pages that follow changes made elsewhere
  (About, Displays, Sound, Appearance, Firewall, Date & time, Security, VPN, Power; Battery every 30 s, Bluetooth's
  controllers every 5 s, the app list every 4 s) are read again on a thread of their own, and the window wakes only when what
  was read differs from what the page shows; the reads stop while something is dragged or typed and while the window is in
  the background. The settings folder is watched with inotify (the text size, reduced motion, the style and the accent wake it
  when written). Live readouts (the graphics card's and the processor's graphs, the fans, the camera and the microphone) draw
  only while they are on screen; the Wi-Fi list wakes the window once per scan (every 12 s) while it is on screen and the
  window is in front. Measured in the compositor's test machine (`packages/compositor/tests/drm-vm.sh`, OpenGL ES on virgl,
  60 s idle with the panel and Settings on General): the compositor about 1 ms of processor time, as with the panel alone, and
  Settings itself none. Headless (Mesa in software, 30 s on General): no new
  pictures and 0.001% of a core in Settings. The thread that waits for dragged files (yggdrasil-ui's `dnd.rs`, in Minos too)
  sleeps until the compositor says something: with nothing going on it is not woken once in 20 s. Until 2026-12-24 it looked
  66 times a second, 0.18% of a core in a debug build. It ends before the window does, also in the middle of a drag
  (`tests/dnd.rs` in the compositor).
- **SIGTERM, SIGINT and SIGHUP** (`src/quit.rs`) close the window as its close button does, and the
  single-instance socket goes with it (a forced end after 3 s if the window cannot draw any more); Settings unblocks them
  itself, so a shutdown never waits for it, and the compositor does not pass them on blocked either. Tests: `quit.rs` (each signal, with the
  mask blocked by the parent and not), `tests/apps.rs` in the compositor (the real Settings ends with 0 on SIGTERM).
- **labyrinth-launch ID** starts an app inside its own systemd scope and slice (`lapp_<id>.slice`; no dash in the name, so it
  sits directly under the user manager). The panel (dock, start menu) and Settings use it. It counts launches
  (~/.local/share/labyrinth/app-usage.json) and applies the app's sandbox settings
  (~/.config/labyrinth/apps/ID.json).
- **Network** (labyrinth-appnet, run with pkexec): one nftables table `inet labyrinth_apps` with a rule per limited app
  matching its slice (`socket cgroupv2 level 4 "user.slice/user-UID.slice/user@UID.service/lapp_ID.slice"`). Modes: block
  (also refuses lookups to the local DNS resolver), Ethernet only (`en*`, `eth*`), Wi-Fi only (`wl*`). Rules live in
  /etc/labyrinth/app-network.json. nft needs the cgroup to exist when it loads a rule, so
  `labyrinth-appnet-prepare.service` (user) starts the slices at login and asks `labyrinth-appnet.service` (system) to load
  the rules; a polkit rule lets an active local user start only that service. Verified on real traffic: block, Ethernet-only
  (this PC is on Wi-Fi, so blocked) and Wi-Fi-only each behaved, and an app outside the slice was unaffected.
- **Privacy sandbox** (experimental, only with bubblewrap installed): bubblewrap, set per app. "Chosen folders" gives the app a tmpfs home with only those
  folders (and its own config/cache/data folders) bound in; "cannot see other programs" gives it its own PID namespace.
  Verified with the calculator: its home showed only the shared folder, and only two processes were visible.
  Also started, with the sandbox on and chosen folders empty: Ghostty (GTK) and Vivaldi (Chromium): both came up and Vivaldi
  opened a window (not driven further). Because the app's own folders are shared, Vivaldi used its normal profile.
- **Power limits** (`/usr/lib/yggdrasil/powerlimit`): /etc/yggdrasil/power-limits.json (read from /etc/labyrinth/ until the first
  change); the root service `yggdrasil-powerlimit.service` (the operating system switches it on) applies the active mode's limits on every mode change (CPU: `scaling_max_freq` as a percent
  of `cpuinfo_max_freq`; GPU: `nvidia-smi -pl`). Verified on the RTX 2080 Ti and the Intel pstate CPU; restored to defaults.
  On the Power page they sit in the Power mode group, under the mode selector, for the mode that is selected: Processor, then
  Graphics card (each with a reset icon left of its slider); choosing another mode shows and changes that mode's limits (my layout).
  While the graphics card unlock is armed or measured, `/var/lib/yggdrasil/gpu-unlock/power-hold` exists and no mode goes above
  the card's default watts (the modes' own limits stay saved and come back when the hold ends); `powerlimit get` reports it as
  `gpu.hold` and the slider stops there. `powerlimit watch` is a part of yggdrasil-power (below).
- **Graphics card page** (my design; `src/gpu.rs`): the Graphics card row's title opens it. An
  Afterburner-style panel for an NVIDIA card: a live readout (temperature, power against the limit, core and memory clocks,
  load, video memory, fans, and what is holding the clocks back) with the last two minutes as small graphs, each on its own
  fixed scale, the value at a moment on hover; the selected power mode's power limit; and the fans (`/usr/lib/yggdrasil/gpufan`):
  the card's own control, one speed, or a curve edited by dragging its points. The readout is one `nvidia-smi -lms 1000` that
  runs only while the panel is on screen. Nothing on the page overclocks.
  - **Pop-out:** the icon next to the page's title opens the same panel in its own window, `yggdrasil-settings --gpu-window`
    (app id `yggdrasil-gpu`), started as a process of its own, so it stays open after Settings is closed. Only one at a time:
    a second start brings the first forward.
  - **Fans:** `gpufan set` (pkexec, `auth_admin_keep`) saves /etc/yggdrasil/gpu-fan.json and starts or stops the root
    service `yggdrasil-gpufan`, which drives the fans through NVML (no X server needed). Never below the card's lowest
    speed; at 85 °C or more, full speed. A speed comes down only once the card is 3 °C cooler. If the temperature cannot be
    read, the fans go back to the card. Stopping the service, or a crash (`ExecStopPost`), gives the fans back to the card;
    checked on the RTX 2080 Ti with a kill -9. Rust (below). Tests: `packages/power-helpers/src/gpufan/tests.rs`.
  - **Fixtures:** debug builds read `$YGGDRASIL_GPUFAN_FIXTURE` for screenshots of each mode.
- **Cooling: case fans and pumps** (Settings > Power > Cooling, `src/fans.rs`): `casefan` drives a Corsair
  Commander Pro (kernel driver `corsair_cpro`) as the root service `yggdrasil-casefan`.
  - **The page** (Power > Cooling, or `yggdrasil-settings power:cooling`; `power:fans` also works): the processor's and the card's temperatures,
    whether fan control is on, and for each port its speed now (percent and RPM, or "no speed signal").
    - Each card is headed by its port. Its first line is a text box with the person's own name for what is plugged in
      (up to 60 characters; "Graphics card pump", "Top exhaust"), with the speed now on the right. Type makes the port a
      pump or a fan, because no two computers are wired alike.
    - A pump gets one slider, 60-100%.
    - A fan gets Quiet, Balanced (casefan's default) or Cool, or Custom: its own processor and graphics card curves, dragged
      in the same editor as the graphics card's fan curve (`src/curve.rs`, shared).
    - A fan with no speed signal is never set below 35%, because it cannot be seen stopping.
    - **Same curves as:** a fan can run on another fan's curves, so one setting drives both (`"follow": "5"` in the setting; casefan
      copies the leader's curves in when it loads it). Both run at the same percent, each at its own share of its top speed.
      Only a fan that follows nobody can be followed (no chains, no loops), and a pump never follows. A fan with no speed
      signal following curves that go below 35% gets a warning.
    - Connected ports the setting leaves alone are listed, with "Control as a fan".
    - Apply sends the whole setting to `pkexec casefan set -` on stdin (policy `org.yggdrasil.casefan.set`), which cleans it,
      saves it and restarts the service. The page reads `casefan get` every 3 s only while it is open.

    ![Settings > Power > Cooling, a fan's curves](../assets/screenshots/settings-cooling-curves.png)

  - Each connected port has a role: a pump keeps one speed, never below 60%; a fan follows two curves, one for the processor's
    package temperature and one for the graphics card's, and runs at whichever asks for more.
  - At 92 °C on the processor or 83 °C on the card every port runs at 100%. A temperature it cannot read puts every port at
    100% and ends the service, which systemd starts again.
  - After a clean stop, fans go to 60% and the pump to 100%; after a crash (`SERVICE_RESULT` not success), everything goes to
    100%. The Commander Pro keeps the last speed it was given until it loses power; it does not go back to its own stored
    curves by itself.
  - Setting: `/etc/yggdrasil/case-fans.json`. Rust (below). Tests: `packages/power-helpers/src/casefan/tests.rs`.
  - On the owner's PC: port 1 is the graphics card's pump (about 3,830 RPM whatever it is set to), port 6 the 3,000 RPM Noctua
    exhaust, and port 5 the 80mm Noctua over the cables and RAM, which reports no speed (its own curves, never below 35%).
- **Security > Limbo** (`src/limbo_ui.rs`; `yggdrasil-settings security:limbo`): Limbo's sandboxes, written against
  Limbo's protocol (Limbo `docs/SETTINGS_PAGE.md`, "Protocol") through the `limbo` command, so the page never speaks HTTP.
  - Shown without a password (`limbo settings show --json` over `user.sock`, for members of `limbo-users`): Limbo's version,
    whether KVM is available, the space used (base images, the guests' own changes, evidence), each guest (system, running,
    stopped or held, processors, memory, network, its own changes, owner), the runs and hand-started guests, and the Windows
    licenses (masked).
  - **Ask for my password to change Limbo:** the switch (`pkexec limbo settings password on|off`).
  - **Defaults for new guests:** the processors and memory a guest gets when its description names none (0 is Limbo's own, 2 and
    4096 MB; `pkexec limbo settings defaults CPUS MEMORY_MB`, read from `limbo settings show`'s status; needs a Limbo
    with 37099a0). Not looked at on screen.
  - **Start, Stop, Free space…** on the person's own guests: run as the person; when Limbo answers `password_required` the
    same command runs again through pkexec. A held guest has no buttons; its row says "held by Heimdall". Nor has any guest while
    libvirt does not answer (Limbo's state `unknown`, LIM-65): the page says so above the guests, and calls none of them stopped.
  - When Limbo has something to say of a change to a guest (`note` in its answer, e.g. that Windows' installation was already
    started once), it stands under that guest until the next change, and a screen reader says it.
  - When something fails, the page shows what happened and, on a line below, what to do (Limbo's `message` and `remedy`), without
    Limbo's code. An answer that has neither shows its `error`.
  - **More…** on a stopped guest holds what is needed less often: Start without network, Snapshots… and Free space….
  - **Start without network** on a guest that has one starts it without for this once (`limbo instance start NAME --no-network`; needs a
    Limbo with LIM-37). It then needs no password, also with the switch on, unless the guest gets a device or a shared folder it can
    write to. While it runs so, its line says "no network this time", and what it gets at its next start (Limbo's `started_network`).
  - **Snapshots…** on a stopped guest that has a disk of its own (Limbo's LIM-21; needs a Limbo with
    37bdb43). The window lists the guest's snapshots, oldest first, with their times in UTC (`limbo instance snapshots NAME
    --json`, as the person). Take a snapshot now is greyed out at Limbo's limit of 8. Each snapshot has Go back… (what
    changed since is deleted; the snapshot stays) and Delete…, and both ask first (`limbo instance snapshot | restore |
    forget-snapshot`, through pkexec when Limbo asks for the password). Not looked at on screen.
    **Keep snapshots from before each start** (YGG-686: Off, 1, 3 or 5) has Limbo take one by itself and keep the newest ones (`limbo instance set
    NAME --start-snapshots`); they stand under a title of their own in the list and do not count for the limit. The row is only there with
    a Limbo that knows it (LIM-56). When none could be taken, the page says why after the start (Limbo's `note`, shown for every change).
  - **Network** of each own guest (root's choice, so always through pkexec; from its next start): No network, Internet only,
    or Listed addresses. A guest on listed addresses shows each one (address, protocol, port, from the effective `allow` list
    Limbo gives) with Remove, and a field to add one (`ADDRESS:tcp|udp:PORT`, IPv6 and `/BITS` too). `--allow` replaces the
    whole list, so every add or remove sends all of it (`limbo instance set NAME --network allowlist --allow A,B,...`); the
    last address cannot be removed (No network closes it instead). Choosing Listed addresses asks for the first address and
    sends it with the mode.
  - **Windows licenses:** add (name, and the key on stdin, never a command line), through pkexec. The eye beside a key asks for
    the password and shows it (`pkexec limbo license reveal ID`) until the eye is clicked again or the page is left; it is kept
    nowhere else. The trash button turns red at the first click and asks at the second; a click anywhere else puts it back.
    **Use for…** gives the key to one's own Windows guests (`limbo license assign | unassign`, as the person first); it is not
    there without such a guest.
  - **Save a report…**: `pkexec limbo report --since 7d`, with `--plain` (the timeline in plain words, one sentence an event)
    when this Limbo's `limbo report -h` lists it; kept as Markdown in Documents and opened.
  - Quarantine decisions are not here: they are Heimdall's (Security > the monitor's page).
  - A Limbo from before this protocol is named as such ("This version of Limbo is too old for this page"). When Limbo's command can't
    reach it, the page says why and what to do: it isn't running, or the person isn't in `limbo-users`. Read every 5 s only while the page is open.
- **Processor page** (my design; `src/cpu.rs`): the Processor row's title opens it, like the Graphics
  card's, with its own pop-out window (`--cpu-window`, app id `yggdrasil-cpu`).
  - **Readout:** package temperature and the hottest core, clocks (average and fastest), load and package power, with the
    same graphs (they fill their box from the first seconds, then cover the last two minutes). Read from sysfs and /proc once a second while the panel is shown; the power comes from the
    tuning service, because the energy counter is root-only.
  - **Limits:** the selected mode's speed cap (powerlimit), turbo, and the long- and short-term power limits (PL1/PL2,
    35-250 W, with the BIOS's values as the reset).
  - **Multipliers** (a K processor): all cores at once, or by how many cores are busy; never higher with more cores busy,
    up to 3 above the processor's own top.
- **Tuning and its crash guard** (`/usr/lib/yggdrasil/tune`, root service `yggdrasil-tune`; `src/tune.rs`): the processor's
  multipliers (MSR 0x1AD) and the graphics card's clocks (NVML offsets: Afterburner's Core and Mem, and a clock cap that,
  with an offset, undervolts). NVIDIA gives Linux no way to set the card's voltage.
  - **Try, Keep, Undo:** `try` applies values for this session; `keep` makes them start with the computer; Undo and
    Defaults go back.
  - **The guard:** a marker with the boot id exists exactly while something is tuned, and only a clean shutdown removes it.
    A start that finds it from an earlier start (a freeze, a reset, a power cut while tuned) applies nothing and says why,
    until "Turn back on". An NVIDIA Xid in the kernel log while the card's clocks are tuned puts them back at once.
  - **What is guarded:** power limits and turbo are kept in /etc/yggdrasil/tuning.json and applied at every start
    unguarded, since they cannot freeze anything. The processor's own values are read once per start of the computer.
  - **Checked on the i9-9900K and the 2080 Ti** with lower values only (multipliers down one, core -50 MHz) and back.
    Rust (below). Tests: `packages/power-helpers/src/tune/tests.rs`.
- **tune, casefan, gpufan and powerlimit** (`packages/power-helpers`): the four root helpers above. Their interface is what
  Settings and the units rely on: commands, arguments, environment variables, JSON, settings and state files, exit codes, log
  lines, and every safety rule.
  - **Light:** no crate but libc, no async runtime, one thread each; libnvidia-ml is opened at run time (dlopen), so
    without the NVIDIA driver they run and say so. `tune watch` reads the kernel's messages from `/dev/kmsg` instead of a
    `journalctl -k -f` child (journalctl only when /dev/kmsg cannot be opened; the service logs which one it reads).
  - **Memory:** each helper is about 2.8 MB on its own; `nvmlInit` adds about 26 MB in any process (the NVIDIA 620 driver
    maps libcuda and starts a thread), so with the card open each is about 29 MB.
  - **Dry run:** every command takes `--dry-run` (each write is printed as `dry run: ...`, nothing is written: no sysfs, MSR,
    NVML set call, file, systemctl or logger), and with it `--root DIR` (every system path under DIR, the card from
    DIR/nvml.json: no hardware at all) and `--steps N` (N rounds of a service's loop on a virtual clock).
  - **Failures:** a setting whose "ports" is not an object is a failure for casefan: every port at 100%, after a clean stop
    too, since which port is the pump cannot be told. An unexpected error is one "helper: message" line, exit code 1. An
    infinite number from nvidia-smi counts as no answer, like "[N/A]".
  - **Tests:** `cargo test` in `packages/power-helpers` (fake hwmon trees, a fake card, stand-in MSRs, powerlimit's hold).
- **One service, yggdrasil-power** (`packages/power-helpers/src/power.rs`, `/usr/lib/yggdrasil/power`):
  `nvmlInit` costs every process about 26 MB, and three always-on services paid it separately (tune, casefan, and gpufan
  with a curve). yggdrasil-power runs the loops of tune watch, casefan run, gpufan run and powerlimit watch in one process,
  one thread each (no async runtime), with the card opened once and shared (NVML is thread-safe; it is shut down when no
  part holds it).
  - **The old units are switches:** yggdrasil-tune, -casefan, -gpufan and -powerlimit stay, each a oneshot unit that
    requires yggdrasil-power: its start runs `power on PART` (a token in `/run/yggdrasil/power/on/PART`, and it waits until
    the service has the part), its stop `power off PART` (it waits for the part's clean stop). So `systemctl enable`,
    `disable`, `start`, `stop`, `is-active` and the restart that `casefan set` and `gpufan set` run work by the old names, a
    restart of yggdrasil-casefan is still a clean stop of the fans then a fresh read of the setting, and it touches no other
    part (an alias of yggdrasil-power would have restarted tune too, which clears a trial, and `gpufan set auto`'s
    `disable --now` would have stopped everything). yggdrasil-power has no [Install]; the switches pull it in, and it stops
    when none is on. Settings, the polkit rules and the installer (which enables yggdrasil-powerlimit) do not change.
  - **Requires, not BindsTo** (checked with stand-in units in a user manager): with BindsTo a crash of the service
    stopped the switches before its ExecStopPost ran, so that saw no part switched on (casefan's failure stop would have been
    missed), and the restart found nothing to run. With Requires a crash or a kill -9 leaves the switches on for
    ExecStopPost, then systemd restarts them with the service; restarting one switch leaves the service and the others
    alone; stopping the last one stops the service; at the service's start limit the switches end inactive, so `is-active`
    tells the truth.
  - **Upgrading:** the package's pacman hook (`90-yggdrasil-power.hook`, after systemd's reload) runs `power adopt`, which
    restarts each of the four units that still runs its old helper process, so an upgraded system moves into the one service
    at once instead of at its next restart.
  - **Each part's safety stays its own:** a part's loop that fails makes its old ExecStopPost's stop on its thread (casefan:
    every port 100%; gpufan: fans back to the card) and starts again after its old RestartSec, up to its old start limit
    (casefan and gpufan 10 in 120 s; then it stays at its failure stop and its unit is stopped, so `is-active` says so); the
    other parts go on. A panic is caught on the part's thread, which makes its failure stop; every other part makes its
    failure stop too and the service ends with exit code 1. If casefan's loop stops moving for 20 s (stuck in NVML or a
    driver), the supervisor, which never calls NVML, puts every Commander Pro port at 100% through sysfs and ends the
    service with exit code 1. Whatever way the service ends, ExecStopPost (`power stopped`) makes the stop of each part still
    switched on from a new process, and systemd starts the service again after 5 s. Without NVML, casefan cannot read the
    card, so its ports go to 100% as before, while tune and powerlimit go on.
  - **Tests:** the supervisor's rules (switching parts on and off, clean stops, restarts, isolation, a stalled part) have their
    own tests (`src/power/tests.rs`); the merged service's dry run prints each line with its `[part]`.
  - **Memory** (dry runs on a sample of my PC with the real card loaded, `--real-card`): the merged service 29.6 MB resident
    (24.0 MB proportional), six threads; on their own tune 29.1, casefan 28.7, gpufan 28.8 and powerlimit 2.7 MB, 89.2 MB
    together. CPU is about 0.1% of a core for all four.
- **Graphics card unlock** (`/usr/lib/yggdrasil/gpuunlock`; how to use it: Labyrinth OS's
  [GPU_UNLOCK.md, "How to use it"](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/GPU_UNLOCK.md#how-to-use-it)): a "Tensor-rate unlock"
  row under the Graphics card row, only with Developer options on and only for a card listed exactly (device, board, VBIOS, driver series)
  in `/usr/share/yggdrasil/gpu-unlock/supported.json`; any other card gets no row at all, and `gpuunlock status --json` keeps
  the reason.
  - **Method:** nlzy/turing-unlock's kernel module, which loads before the NVIDIA driver and acts only with
    `turing_unlock.targets=` on the command line.
  - **Arming:** asks for the password every time (polkit `auth_admin`), needs the module, its firmware and its mkinitcpio
    hook installed and a visible boot menu, takes a snapshot, and holds the power.
  - **The one-try entry:** arming adds "Labyrinth Linux, graphics card unlock (one try)" to the boot menu. It is a copy of
    the first entry with the option, printed by `/etc/grub.d/41_gpu_unlock` only while armed. The owner picks it by hand at
    a restart; it is never the default.
  - **On systemd-boot:** the one-try entry is GRUB's. On a system that starts through systemd-boot the row says so and has
    no button, and `gpuunlock` reports the state `systemd-boot` and refuses `arm` (exit code 2) before it takes a snapshot,
    with Secure Boot on or off. It reads and writes no GRUB file and never runs grub-mkconfig there, even when the grub
    package left its files behind. A result already recorded (a failed attempt, or an unlock checked at this start) is
    still shown first; a failed one says that another try is not offered on such a computer, and has no "Allow another
    try…". An arming that an earlier version of the helper made there is shown as such (there is no entry to pick), with
    Cancel, which removes it, its entry file and its power hold without grub-mkconfig. With any of these,
    `gpuunlock status --json` gives the reason arming is refused as `arm_blocker`.
  - **Following an attempt:** `yggdrasil-gpu-unlock-boot.service` and `-verify.service` follow it. The attempt is known by
    the option in /proc/cmdline, the result by the module's kernel log, and the entry goes away after its one try. The helper is Rust (`packages/settings-helpers`, `gpuunlock`; the fragment calls `gpuunlock grub-entry`). Tests: `packages/settings-helpers/src/gpuunlock_tests.rs`. A debug build reads the status from
  `$YGGDRASIL_GPUUNLOCK_FIXTURE` (for screenshots of the other states).

## Ask before connecting

An app's page has "Ask before connecting to a new place". In that mode (`labyrinth-appnet set APP ask`) the app may use loopback and
the destinations you have allowed; any other connection is dropped by nftables after one rate-limited log line (with the user id).
Three small pieces turn that into a question:

- `labyrinth-appnet-ask` (root service `labyrinth-appnet-ask.service`) reads those kernel-log lines and makes ONE question per app and
  destination address (not per connection). Allow adds the address to the app's nftables set at once (the app's next retry connects,
  and TCP retries by itself within a second or so) and remembers it in `/var/lib/labyrinth/app-ask.json` (root only, 0600). Deny is
  remembered and never asked again. "Allow all" puts the app back to any connection. No answer: asked again after a minute.
- `labyrinth-appnet-ask-agent` (user service) shows each question as a notification with Allow / Allow all / Deny, with the host name
  when a reverse lookup answers quickly.
- Settings lists "Your allowed and denied places" with Forget (asked again next time). It talks to the service through
  `/run/labyrinth/appnet-ask.sock`, so changing a decision needs no password; the kernel tells the service whose apps are whose.

Only apps you set to Ask are affected, so the package manager, time sync and Heimdall are never asked about. Known limitations: an
address, not a name (a big content network can look like many addresses); your own programs could answer the questions too
(OpenSnitch and Little Snitch share this); a connection waits for your answer, so apps may show a short "connecting" delay the first
time; there are no names from DNS or SNI, no questions for incoming connections, and new apps do not start in Ask.

The three pieces are Labyrinth OS's (`packages/tools`, `appnet_ask.rs`, in its repository), and so are their tests.

## Limits (be honest about them)

- Network rules cover apps started through labyrinth-launch (dock, start menu, Settings). An app started another way, or one
  that was already running, is not in its slice until restarted. Single-instance apps already running elsewhere (a browser)
  need a full restart.
- The sandbox does not cover Flatpak apps, which have Flatpak's own: their pages have **Privacy** in its place
  (`src/flatpak.rs`). "Can see other apps" is there for an app that asks for the session bus or for a way to start programs
  outside its sandbox; any other is told apart in words, as Flatpak hides them from it. "Location" is there on a computer with a
  location service (GeoClue; Labyrinth OS has none): off is a "no" in the portal's list of answers and an override against talking
  to the service directly. Both are Flatpak's own settings in your account (`flatpak override --user`, `flatpak permission-set`),
  and turning a switch on again takes back only what turning it off wrote. A change counts from the app's next start.
- An app that is not a Flatpak has no Location switch.
- "Usage" is the time an app has been running (`labyrinth-appusage`, a user service from packages/appusage that follows each app's scopes in the cgroup tree and counts from an app's first scope to its last; apps running before it started are counted from then; it writes when an app stops and every five minutes while one runs), then launches. The sizes are the app's folders in your home, not the package.
- "Internet" is what an app received and sent in the last 30 days: the kernel counts it for each app's folder in the cgroup tree
  (packages/appusage/README.md, "Bytes"). Only sums per day are kept, on this computer; no addresses. Counted from the first start
  after the update; not counted are system services, guests in Limbo, and programs started outside the desktop (a shell on tty2).
- The Optional software tab and the start of removing packages use pkexec; the live image has a passwordless polkit rule, so
  prompts only appear on an installed system.

## Known limitations

- Flatpak apps: a Flatpak that uses the older window system (X11) can still look at the windows of other X11 programs; its page
  does not say so. Its other permissions (files, devices, sockets) are not shown.
- Software update: the updates count as validated only when an assistant writes the `update_verdict` file (docs/INTEGRATIONS.md);
  there are no advanced options (check automatically, update source, AUR updates).
- Firmware: one device at a time, always its newest release (fwupd's choice); no downgrades, no other branches, no LVFS
  testing remote and no reports to LVFS from the page (fwupdmgr in a terminal does those). Not tried against a real fwupd:
  the page was built from fwupd's source and tested with fixtures.
- The **Network type** is your choice only: Heimdall's suggestion is not shown, and a new network that cannot
  be classified is not asked about.
- Graphics card unlock: it cannot be armed on a computer that starts through systemd-boot (its one-try start is an entry in
  GRUB's boot menu).

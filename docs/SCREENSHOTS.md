# Screenshots

Every picture in the README and docs/ is in `assets/screenshots`. Applications are shown as windows on a 1920×1080 desktop,
in the dark style unless a picture's name ends in `-light`. Everything in them is made up: the account (Example User), the
computer (example-pc), its files, networks, devices and numbers. The times in made-up notifications are written as the clock in the
picture is.

## Making them again

    scripts/screenshots.sh                  # builds what it needs (debug), then every picture into assets/screenshots
    scripts/screenshots.sh --only settings  # only the pictures whose name matches
    scripts/screenshots.sh --list           # their names

One command makes every picture in the README and docs/ (except `safe-mode.png`, which is from a test machine) from this repository's own build, on Yggdrasil's headless compositor
(`yggdrasil-compositor --headless`, [COMPOSITOR.md](COMPOSITOR.md)) with the panel, and never touches the running
desktop: nothing opens on the screen, and it all runs in a bubblewrap sandbox with a blank /home, /run and /tmp, so the desktop's
runtime folder, its session and system buses, the network and the input devices are not there. The made-up computer is in
`tests/screenshots` (the account, a home folder with a few files, the processor and memory, a disk, a graphics card, a laptop's
sensors, stand-ins for the programs the apps run directly, and a small app catalog for the pictures of Agora's add-ons and updates) and in Settings' fixtures (`packages/settings/tests/fixtures`: `system.json`,
`laptop.json`, `wifi.json`, `peripherals.json`, read only by a debug build; the scan in `wifi.json` is what `cargo run --example made_up_scan` in packages/wifiscan prints). A picture takes 15 to 20 seconds, all of them about
45 minutes; each waits until the screen stops changing. The installer pictures use `yggdrasil-installer --demo PAGE`, and the lock screen is its test build
(a stand-in password check). The `fastfetch` picture, for Labyrinth OS's own pages, is the system's Ghostty with someone
typing `fastfetch`: Labyrinth's Ghostty settings and fastfetch's logo and colors are copied into `tests/screenshots/ghostty` and
`tests/screenshots/fastfetch`, and every line fastfetch prints there is a made-up value written in that config, so nothing is
read from the computer that makes the picture (it needs `ghostty` and `fastfetch` installed). The icons are **Liki** ([LIKI.md](LIKI.md)), as a new Labyrinth account has it: the
example account's `appearance.conf` says `icons = Liki`, and inside the sandbox this build's `liki-build` (built with the rest,
debug) makes the package's pack (`--natives-only`, into `/usr/share/icons/Liki`, an empty folder laid over this computer's on a
throw-away layer, so it does not matter whether `liki-icon-theme` is installed here) and the account's own in
`/home/example/.local/share/icons/Liki`, with a new account's shape and style (glyph, brand) and its accent. Both read the logos
from this repository (`packages/liki/share`, through `LIKI_BRAND_ICONS`) and the apps installed as the sandbox sees them, and
write nowhere outside the sandbox. In CI the account's pack is made the
same way and the container's `/usr/share/icons` is left as it is. Fylgja's Top apps are made up too
(`tests/screenshots/panel-fixture.json`).

The operating system in the pictures is Labyrinth OS, from copies here and not from the computer that makes them: its integration
files and Sarina's ([INTEGRATIONS.md](INTEGRATIONS.md)) in `tests/screenshots/integrations`, its app catalog (the picture of Agora's
first page) and wallpaper in `tests/screenshots/labyrinth`, `/etc/os-release` and the dock in `tests/screenshots/etc`. When Labyrinth
changes one of them, I copy it again. The bar items are this repository's own, and the weather is a stand-in.

The apps that are installed are this repository's own, Saga and Spotify (`tests/screenshots/applications`) and a few of a new
installation that are taken from this computer (`APPS` in the script: the dock's other apps, btop, VLC). Their launchers, the icons, and the
fonts are all that a picture takes from it. How full the disk is, how busy the processor and the disk are, their
temperature, and the Wi-Fi in the bar are made up as well: the script writes the load while it runs (`load`), `statvfs` and
`lsblk` answer with the same 1.8 TB disk. The pictures of Minos and the Task Manager's Performance page read those. Google Drive is connected in Minos as in Settings (`tests/screenshots/proc/mountinfo`). The desktop is an Intel Core i9-9900K with a GeForce RTX 2080 Ti (and the
processor's UHD Graphics 630): `tests/screenshots/proc/cpuinfo`, the cards' sysfs files in `tests/screenshots/drm`, and the
NVIDIA card's numbers from stand-ins, `nvidia-smi` for Fylgja (`tests/screenshots/bin/standin`) and `libnvidia-ml.so.1` for the
Task Manager (`tests/screenshots/nvml`, a small Rust library the script builds); Settings reads the cards from its fixture's
`lspci`. The laptop keeps its own processor (`tests/screenshots/laptop/proc/cpuinfo`).

An app with a repository of its own keeps its list there, and the same command takes its pictures: `scripts/screenshots.sh
--from ../Saga` builds Saga and writes its `docs/screenshots`. The app's `tests/screenshots/shots.sh` says what each picture
shows and what is done in the window first, and `tests/screenshots/home` holds its made-up files (the script's header has the
details; the list is run as a script on this computer too, so only from a checkout I trust).

A new picture is one `shot` line in the script, and a click or typing before it one `ACTIONS` entry. `press NAME` clicks the
control of that name, as a screen reader has it, so it still works when a page gets longer; `names` prints every name there is.
`tap X Y` is for what has no name. When a step finds nothing, that picture isn't made and the old file stays; the others are made,
and the command ends with an error and the names of those that are missing. After each step the pointer goes to an empty
place, and each app starts from the same account, so nothing from one picture shows in the next.

CI's `compositor-headless` job runs it on Settings' pages, so it keeps working.

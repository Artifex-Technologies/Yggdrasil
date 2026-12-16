# Screenshots

Every picture in the README and docs/ is in `assets/screenshots`. Applications are shown as windows on a 1920×1080 desktop,
in the dark style unless a picture's name ends in `-light`. Everything in them is made up: the account (Example User), the
computer (example-pc), its files, networks, devices and numbers.

## Making them again

    scripts/screenshots.sh                  # builds what it needs (debug), then every picture into assets/screenshots
    scripts/screenshots.sh --only settings  # only the pictures whose name matches
    scripts/screenshots.sh --list           # their names

One command makes every picture in the README and docs/ from this repository's own build, on Yggdrasil's headless compositor
(`yggdrasil-compositor --headless`, [COMPOSITOR.md](COMPOSITOR.md)) with the panel, and never touches the running
desktop: nothing opens on the screen, and it all runs in a bubblewrap sandbox with a blank /home, /run and /tmp, so the desktop's
runtime folder, its session and system buses, the network and the input devices are not there. The made-up computer is in
`tests/screenshots` (the account, a home folder with a few files, the processor and memory, a graphics card, a laptop's sensors, and
stand-ins for the programs the apps run directly) and in Settings' fixtures (`packages/settings/tests/fixtures`: `system.json`,
`laptop.json`, `wifi.json`, `peripherals.json`, read only by a debug build). It takes about 10 minutes; each picture waits until
the screen stops changing. The installer pictures use `yggdrasil-installer --demo PAGE`, and the lock screen is its test build
(a stand-in password check). The `fastfetch` picture, for Labyrinth OS's own pages, is the system's Ghostty with someone
typing `fastfetch`: Labyrinth's Ghostty settings and fastfetch's logo and colours are copied into `tests/screenshots/ghostty` and
`tests/screenshots/fastfetch`, and every line fastfetch prints there is a made-up value written in that config, so nothing is
read from the computer that makes the picture (it needs `ghostty` and `fastfetch` installed). A new picture is one `shot` line in the script, and a click or typing before it one `ACTIONS` entry.
CI's `compositor-headless` job runs it on Settings' pages, so it keeps working.

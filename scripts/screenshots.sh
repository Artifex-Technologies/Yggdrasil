#!/bin/bash
# screenshots.sh: every screenshot in the README and docs/, made again from this repository's own build on Yggdrasil's headless
# compositor (packages/compositor --headless), with made-up data only. It never touches the running desktop: no window opens,
# nothing is drawn on a screen, and everything runs in a sandbox (bubblewrap) that cannot see the desktop's runtime folder, its
# session or system bus, your home, the network or any device.
#
#   scripts/screenshots.sh [--no-build] [--from CHECKOUT] [--out DIR] [--only REGEX] [--list]
#
#   --no-build     use what is already built in target/ (debug builds: Settings reads its fixtures only in a debug build)
#   --from CHECKOUT  the pictures of an app that has a repository of its own (Saga, Apollo), from its checkout: the list in its
#                  tests/screenshots/shots.sh (below) in place of this one's, into its docs/screenshots
#   --out DIR      where the pictures go (default assets/screenshots)
#   --only REGEX   only the pictures whose name matches (e.g. 'settings-power' or '^settings-')
#   --list         the pictures it makes, and stop
#
# Each picture is 1920x1080: the panel (wallpaper, top bar, dock) with the app as a window, in the dark style (in the light style
# for a name ending in "-light"; in the Windows-style layout, the taskbar in place of the bar and the dock, for a Settings picture
# whose name has "-windows"). The made-up system is in tests/screenshots: the account "example" (Example User) on "example-pc",
# a home folder with a few files, stand-ins for the programs the apps run directly (tests/screenshots/bin/standin), a
# laptop's sensors and, for the desktop, an Intel Core i9-9900K that is a little busy, its temperature, its one disk
# (tests/screenshots/hwmon, block) and its graphics (tests/screenshots/drm: UHD Graphics 630 and a GeForce RTX 2080 Ti, made-up
# numbers through stand-ins for nvidia-smi and NVML, tests/screenshots/nvml); Settings' pages get theirs from its fixtures
# (packages/settings/tests/fixtures: system.json, laptop.json, wifi.json, peripherals.json, displays-single.json). The apps that are
# installed are this repository's, Saga and Spotify (tests/screenshots/applications) and the few that APPS names; the operating system's part
# (its integration files, Sarina's, Agora's catalog, the wallpaper, /etc/os-release) is a copy of Labyrinth OS's, in
# tests/screenshots/integrations, labyrinth and etc. Each app starts from the same account: what one writes ends with it.
# Two sandboxes are made, a desktop computer and a laptop (a battery, no fan controller). The icons are Liki, made in the sandbox by
# this build's liki-build.
#
# An app's own tests/screenshots/shots.sh is bash, read by this script after its own list: it defines shots() (`shot NAME desktop
# app PROGRAM [ARGS...]`, the program from the checkout's target/debug) and sets ACTIONS=(...); a before_app() in it runs in the
# sandbox before each app starts (clear its state, export what it reads). The files in its tests/screenshots/home are put into the
# account's home folder; the checkout is /run/ygg/app in the sandbox ($APP).
#
# YGG_SHOT_FONTS=DIR adds the font files in DIR (the account's own fonts inside), for the Font pages' pictures on a computer
# that does not have the fonts to choose from installed (Labyrinth's font packages, unpacked).
#
# Needs bwrap (bubblewrap), dbus-daemon and busctl; for the clicks by name at-spi2-core and python-dbus, for the fastfetch picture
# ghostty and fastfetch, for the player VLC's plugins, for the clipboard wl-clipboard, for the color picker grim. In CI (CI=true,
# already a throw-away container) it runs without bwrap.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
data=$repo/tests/screenshots
fixtures=$repo/packages/settings/tests/fixtures
SIZE=1920x1080
# the files in this computer's /usr/share/applications that the pictures have, when they are there: the dock's apps, and a few of a
# new installation (a pattern). This repository's own apps are always there
APPS='(vivaldi-stable|com\.mitchellh\.ghostty|obsidian|steam|btop|vlc)\.desktop|.*\.list'

# ------------------------------------------------------------------ the pictures
# shot NAME MACHINE KIND ARGS...
#   settings PAGE FIXTURE [SCROLL]   yggdrasil-settings PAGE with packages/settings/tests/fixtures/FIXTURE.json (scrolled SCROLL px)
#   app PROGRAM [ARGS...]            one of target/debug's programs as a window
#   agora PAGE                       Agora on PAGE (AGORA_PAGE) of a made-up system: its catalog and what is installed there are in
#                                    tests/screenshots/agora (`discover` has Labyrinth OS's catalog, tests/screenshots/labyrinth)
#   panel desktop|plain|start|calendar|fylgja N   the panel alone (with or without made-up notifications), its start menu,
#                                    calendar, or Fylgja on section N
#   panel older                      its notice in an older version (tests/screenshots/older)
#   panel taskbar EDGE [start|quick|centre-dnd|centre-focus]   the Windows-style layout: the taskbar on EDGE (unlocked), with its
#                                    start menu, quick settings (its Wi-Fi, sound and the rest: tests/screenshots/panel-fixture.json)
#                                    or the notification centre open (made-up notifications; Do not disturb on, or a Focus of 25
#                                    minutes running)
#   tiled macos|windows              Minos, Settings and Pictures, opened one after the other on a tiling workspace, in that layout
#   lock [DESIGN]                    the lock screen (its test-auth build), in DESIGN (lock.conf's word) or the one it starts with
#   greeter [DESIGN]                 the login screen, as the whole screen
#   player                           the video player with a film of this repository's (tests/screenshots/films)
#   words                            the picture viewer with the words of a sign found (tests/screenshots/words)
#   clipboard                        the clipboard's window, after a few made-up copies
#   colorpicker                      the colour picker over a picture in the Picture Viewer
#   ruler                            Screen Ruler over the calculator
#   password                         the password box, asked by a made-up installation in Agora
#   term                             Ghostty, Labyrinth OS's terminal (the system's /usr/bin/ghostty), with Labyrinth's look and
#                                    bash (tests/screenshots/ghostty); fastfetch shows a made-up system (tests/screenshots/fastfetch)
# and what to do in the window before the picture, ";" between the steps: `press NAME` (a click on the control of that name, as a
# screen reader has it, wherever it is; `press NAME*`, the first whose name begins so; `press NAME @ PART`, the one in the part of
# that name; `names` prints them all), `tap X Y` (a click at a place, for what has no name), `hover X Y` (the pointer stays there in
# the picture; after every other step it goes where nothing reacts to it), `wait S` (seconds), `window X Y W H` (the app's window
# there, at that size), `draw X Y X Y...` (the button held from the first point through the others) or any compositor control
# command (`yggdrasil-compositor ctl`, e.g. `type TEXT`); `agents-demo` writes the Agents item's made-up agents. A step that fails
# makes no picture: the others are made, and the script ends with the names of those that were not
declare -A ACTIONS=(
    [settings-shortcuts-keys]="press Change Win + Q*; wait 1"
    [settings-cooling-curves]="press Edit…; wait 1"
    [settings-peripherals-lighting-effect]="press Effect; wait 1; press Reactive; key escape; wait 2"
    [settings-network-before-signin]="pointer 1088 600; scroll 300; wait 1; scroll 300; wait 1; scroll 300; wait 2"
    [settings-peripherals-lighting-colour]="press Match the desktop's color; wait 1; press All devices together; wait 2"
    [settings-displays-connect]="tap 1407 525"
    [settings-storage-cleanup-ask]="press Clean up; wait 2"
    [settings-storage-cleanup-big]="press Choose Large old files; wait 1"
    [settings-storage-cleanup-system]="pointer 1100 600; wheel 30; wait 2"
    [settings-lock-screen-designs]="wait 30"
    [settings-restore-once]="press Restart into…; wait 2"
    [lock-screen]="key Left; wait 3"
    [lock-screen-mist]="key Left; wait 3"
    [settings-wallpaper]="wait 30"
    [settings-font]="wait 20"
    [settings-fonts-installed]="wait 20"
    [taskmanager-processes]="tap 514 500; wait 1"
    [taskmanager]="wait 3; press GPU; wait 5"
    [taskmanager-disk]="press Disk 0 (nvme0n1); wait 1"
    [taskmanager-narrow]="window 640 220 640 662; wait 1; tap 713 533; wait 1"
    [taskmanager-tree]="window 410 168 1100 700; wait 1; press Tree; wait 1; press cargo (1410); key Left; wait 1; press spotify (1361); wait 1"
    [events-security]="press Error, unix_chkpwd: password check failed for user (example); wait 2"
    [minos-privacy-menu]="pointer 900 322; click right; wait 3"
    [calculator]="type 1299*12"
    [calculator-scientific]="window 370 200 1180 680; wait 1; type 1299*12; key return; wait 1; key escape; type sqrt(2)*sin(30)+3^4"
    [settings-software-update-available]="press Available updates; wait 2"
    [settings-software-update-history]="press Update history; wait 3; press Nov 12, 2026*; wait 2"
    [settings-network-heimdall]="press Lantern Hall details; wait 4; pointer 1100 600; scroll 200; wait 1; scroll 200; wait 1; scroll 200; wait 1; scroll 150; wait 2"
    [agents]="agents-demo; wait 70; press Agents, *; wait 3"
    [agents-sarina]="agents-demo; wait 70; press Agents, *; wait 3; press Sarina; wait 2"
    [minos-tags]="pointer 657 392; click right; wait 1; press Tags; wait 1"
    [minos-convert]="pointer 657 354; click right; wait 1; press Convert to; wait 1"
    [minos-actions]="press Recipes.md; key ctrl+shift+p; wait 1; type co; wait 1; key Down; wait 1"
    [pictures-text]="key t; wait 3; draw 860 480 900 500 1100 560; wait 1"
    [minos-go-to-folder]="key ctrl+k; wait 2"
    [minos-go-to-folder-light]="key ctrl+k; wait 2; type doc; wait 1"
    [minos-top]="press Recipes.md"
    [minos-top-light]="press Recipes.md; press Group by; wait 1; press Type; wait 1"
    [minos-properties]="press Recipes.md; key alt+Return; wait 2"
    [minos-settings]="press Settings; wait 2"
    [settings-cloud-drives-add]="press Add a cloud drive…; wait 2; press Provider; wait 1"
    [settings-cloud-drive-page]="press Google Drive details; wait 2"
    [settings-report-problem]="press Report a problem; wait 2; type A window opened on the wrong screen after I restarted.; wait 1; press Create report; wait 12"
    [taskbar-menu]="pointer 1320 1056; click right; wait 1"
    [quick-settings-wifi]="press Wi-Fi networks; wait 2"
    [login-screen]="wait 5"
    [installer-disk-manual]="pointer 1330 600; scroll 320; wait 1; pointer 800 530; scroll 300; wait 1"
    [installer-disk-beside-shrink]="window 410 140 1100 750; wait 1"
    [installer-disk-beside-shrink-light]="window 410 140 1100 750; wait 1"
    [player]="key Right; key Right; key Right; key space; wait 1; hover 970 510"
    [screen-ruler]="hover 890 610; wait 1"
    [colour-picker]="hover 1115 410; wait 1"
    [password-box]="wait 1; type example"
    [fastfetch]="wait 2; type fastfetch; key return; wait 3"
)
shots() {
    shot desktop                        desktop panel desktop
    shot start-menu                     desktop panel start
    shot calendar                       desktop panel calendar
    shot fylgja-stats                   desktop panel fylgja 2
    shot fylgja-notifications           desktop panel fylgja 3
    shot older-version                  desktop panel older
    shot taskbar-menu                   desktop panel taskbar bottom
    shot taskbar-left-start             desktop panel taskbar left start
    shot quick-settings                 desktop panel taskbar bottom quick
    shot quick-settings-wifi            desktop panel taskbar bottom quick
    shot notification-centre            desktop panel taskbar bottom centre-dnd
    shot notification-centre-left-focus desktop panel taskbar left centre-focus
    shot tiled                          desktop tiled macos
    shot tiled-windows                  desktop tiled windows
    shot settings-general               desktop settings general system
    shot settings-accessibility         desktop settings accessibility system
    shot settings-storage               desktop settings storage system
    shot settings-storage-cleanup       desktop settings storage:cleanup system
    shot settings-storage-cleanup-ask   desktop settings storage:cleanup system
    shot settings-storage-cleanup-big   desktop settings storage:cleanup system
    shot settings-storage-cleanup-system desktop settings storage:cleanup system
    shot settings-software-update       desktop settings software system
    shot settings-software-update-available desktop settings software system
    shot settings-software-update-history desktop settings software system
    shot settings-language              desktop settings language system
    shot settings-weather               desktop settings weather laptop
    shot settings-network               desktop settings network wifi
    shot settings-network-heimdall      desktop settings network wifi
    shot settings-network-before-signin desktop settings network wifi
    shot settings-bluetooth             desktop settings bluetooth system
    shot settings-vpn                   desktop settings vpn system
    shot settings-vpn-add               desktop settings vpn:add system
    shot settings-displays              desktop settings displays system
    shot settings-displays-connect      desktop settings displays system
    shot settings-displays-single       desktop settings displays displays-single
    shot settings-sound                 desktop settings sound system
    shot settings-peripherals-mouse     desktop settings peripherals:mouse peripherals
    shot settings-peripherals-razer     desktop settings peripherals:mouse peripherals 600
    shot settings-peripherals-keyboard  desktop settings peripherals:keyboard peripherals
    shot settings-shortcuts-keys        desktop settings peripherals:shortcuts system
    shot settings-peripherals-lighting  desktop settings peripherals:lighting peripherals
    shot settings-peripherals-lighting-colour desktop settings peripherals:lighting peripherals
    shot settings-peripherals-lighting-effect desktop settings peripherals:lighting peripherals
    shot settings-camera                desktop settings peripherals:camera system
    shot settings-microphone            desktop settings peripherals:microphone system
    shot settings-printers              desktop settings printers system
    shot settings-power                 desktop settings power system
    shot settings-power-laptop          laptop  settings power laptop
    shot settings-battery               laptop  settings battery laptop
    shot settings-cooling               desktop settings power:cooling system
    shot settings-cooling-curves        desktop settings power:cooling system 720
    shot settings-appearance            desktop settings appearance system
    shot settings-appearance-layout     desktop settings appearance system 294
    shot settings-appearance-dock       desktop settings appearance:dock system
    shot settings-appearance-taskbar-windows desktop settings appearance:taskbar system
    shot settings-font                  desktop settings appearance:font system
    shot settings-font-text             desktop settings appearance:font-text system
    shot settings-font-code             desktop settings appearance:font-code system
    shot settings-fonts-installed       desktop settings appearance:font system 434
    shot settings-lock-screen-designs   desktop settings appearance:lock system 390
    shot settings-wallpaper             desktop settings appearance:wallpaper system
    shot settings-assistant             desktop settings assistant system
    shot settings-tools                 desktop settings tools system
    shot settings-apps-list             desktop settings apps system
    shot settings-cloud-drives          desktop settings cloudstorage system
    shot settings-cloud-drives-add      desktop settings cloudstorage system
    shot settings-cloud-drive-page      desktop settings cloudstorage system
    shot settings-default-apps          desktop settings default system
    shot settings-games                 desktop settings games system
    shot settings-security              desktop settings security system
    shot settings-security-privacy      desktop settings security system 500
    shot settings-distress-open         desktop settings security:distress system
    shot settings-distress              desktop settings security:distress-demo system
    shot settings-distress-sections     desktop settings security:distress-demo-mid system
    shot settings-distress-warning      desktop settings security:distress-demo-warn system
    shot settings-firewall              desktop settings firewall system
    shot settings-users                 desktop settings users system
    shot settings-restore               desktop settings restore system
    shot settings-restore-once          desktop settings restore system
    shot settings-date-time             desktop settings datetime system
    shot settings-date-time-light       desktop settings datetime system
    shot settings-about                 desktop settings about system
    shot settings-report-problem        desktop settings about system
    shot minos-explorer                 desktop app minos /home/example/Documents
    shot minos-privacy-menu             desktop app minos /home/example/Music
    shot minos-tags                     desktop app minos /home/example/Documents
    shot minos-convert                  desktop app minos /home/example/Pictures
    shot minos-actions                  desktop app minos /home/example/Documents
    shot minos-go-to-folder             desktop app minos /home/example/Music
    shot minos-go-to-folder-light       desktop app minos /home/example/Music
    shot minos-top                      desktop app minos /home/example/Documents
    shot minos-top-light                desktop app minos /home/example/Documents
    shot minos-properties               desktop app minos /home/example/Documents
    shot minos-settings                 desktop app minos /home/example/Documents
    shot minos-transfers                desktop app minos /home/example/Documents --demo-transfers
    shot minos-transfers-collapsed      desktop app minos /home/example/Documents --demo-transfers=collapsed
    shot minos-transfers-failed         desktop app minos /home/example/Documents --demo-transfers=failed
    shot minos-transfers-light          desktop app minos /home/example/Documents --demo-transfers
    shot taskmanager-processes          desktop app yggdrasil-taskmanager --demo
    shot taskmanager                    desktop app yggdrasil-taskmanager --tab gpu
    shot taskmanager-tree               desktop app yggdrasil-taskmanager --demo --tab details
    shot taskmanager-disk               desktop app yggdrasil-taskmanager --demo --tab performance
    shot taskmanager-connections        desktop app yggdrasil-taskmanager --demo --tab connections
    shot taskmanager-history            desktop app yggdrasil-taskmanager --demo --tab history
    shot taskmanager-narrow             desktop app yggdrasil-taskmanager --demo
    shot events                         desktop app yggdrasil-events --demo
    shot events-security                desktop app yggdrasil-events --demo security
    shot events-setup-light             desktop app yggdrasil-events --demo setup
    shot events-problems                desktop app yggdrasil-events --demo problems
    shot sarina                         desktop app yggdrasil-sarina --demo
    shot sarina-notes                   desktop app yggdrasil-sarina --demo notes
    shot sarina-notes-light             desktop app yggdrasil-sarina --demo notes
    shot marketplace                    desktop agora discover
    shot marketplace-addons             desktop agora detail:paint-studio
    shot marketplace-updates            desktop agora updates
    shot calculator                     desktop app yggdrasil-calculator
    shot calculator-scientific          desktop app yggdrasil-calculator
    shot pictures                       desktop app yggdrasil-pictures "/home/example/Pictures/Evening hills.png"
    shot pictures-text                  desktop words
    shot installer-welcome              desktop app yggdrasil-installer --demo welcome
    shot installer-appearance           desktop app yggdrasil-installer --demo appearance
    shot installer-network              desktop app yggdrasil-installer --demo network
    shot installer-network-hidden       desktop app yggdrasil-installer --demo network-hidden
    shot installer-keyboard             desktop app yggdrasil-installer --demo keyboard
    shot installer-timezone             desktop app yggdrasil-installer --demo timezone
    shot installer-timezone-light       desktop app yggdrasil-installer --demo timezone
    shot installer-disk                 desktop app yggdrasil-installer --demo disk
    shot installer-disk-manual          desktop app yggdrasil-installer --demo disk-manual
    shot installer-disk-two             desktop app yggdrasil-installer --demo disk-two
    shot installer-disk-two-ask         desktop app yggdrasil-installer --demo disk-two-ask
    shot installer-summary-two          desktop app yggdrasil-installer --demo summary-two
    shot installer-disk-erase           desktop app yggdrasil-installer --demo disk-erase
    shot installer-disk-beside          desktop app yggdrasil-installer --demo disk-beside
    shot installer-disk-beside-light    desktop app yggdrasil-installer --demo disk-beside
    shot installer-disk-beside-full     desktop app yggdrasil-installer --demo disk-beside-full
    shot installer-disk-beside-full-light desktop app yggdrasil-installer --demo disk-beside-full
    shot installer-summary-beside       desktop app yggdrasil-installer --demo summary-beside
    shot installer-summary-beside-light desktop app yggdrasil-installer --demo summary-beside
    shot installer-disk-beside-shrink   desktop app yggdrasil-installer --demo disk-beside-shrink
    shot installer-disk-beside-shrink-light desktop app yggdrasil-installer --demo disk-beside-shrink
    shot installer-disk-beside-shrink-ask desktop app yggdrasil-installer --demo disk-beside-shrink-ask
    shot installer-disk-beside-shrink-ask-light desktop app yggdrasil-installer --demo disk-beside-shrink-ask
    shot installer-summary-beside-shrink desktop app yggdrasil-installer --demo summary-beside-shrink
    shot installer-summary-beside-shrink-light desktop app yggdrasil-installer --demo summary-beside-shrink
    shot installer-disk-beside-refused  desktop app yggdrasil-installer --demo disk-beside-refused
    shot installer-disk-beside-refused-light desktop app yggdrasil-installer --demo disk-beside-refused
    shot installer-summary-battery      desktop app yggdrasil-installer --demo summary-battery
    shot installer-summary-battery-light desktop app yggdrasil-installer --demo summary-battery
    shot installer-summary-started      desktop app yggdrasil-installer --demo summary-started
    shot installer-summary-updates      desktop app yggdrasil-installer --demo summary-updates
    shot installer-summary-updates-waiting desktop app yggdrasil-installer --demo summary-updates-waiting
    shot installer-installing           desktop app yggdrasil-installer --demo installing
    shot installer-done                 desktop app yggdrasil-installer --demo done
    shot installer-failed               desktop app yggdrasil-installer --demo failed
    shot installer-account              desktop app yggdrasil-installer --demo account
    shot installer-account-passwords-differ desktop app yggdrasil-installer --demo error-account-passwords-differ
    shot installer-account-passwords-differ-light desktop app yggdrasil-installer --demo error-account-passwords-differ
    shot installer-browsers             desktop app yggdrasil-installer --demo browsers
    shot installer-extras               desktop app yggdrasil-installer --demo extras
    shot lock-screen                    desktop lock
    shot lock-screen-mist               desktop lock mist
    shot login-screen                   desktop greeter split
    shot player                         desktop player
    shot clipboard                      desktop clipboard
    shot colour-picker                  desktop colorpicker
    shot screen-ruler                   desktop ruler
    shot password-box                   desktop password
    shot fastfetch                      desktop term
    # last: the Agents pill stays in the bar once its made-up agents are written
    shot agents                         desktop panel plain
    shot agents-sarina                  desktop panel plain
}

# ------------------------------------------------------------------ the outside: build, then one sandbox per machine
outside() {
    local build=1 out='' only='' list=0 from=''
    while [ $# -gt 0 ]; do
        case "$1" in
        --no-build) build=0 ;;
        --from) from=$(cd "$2" && pwd); shift ;;
        --out) out=$(mkdir -p "$2" && cd "$2" && pwd); shift ;;
        --only) only=$2; shift ;;
        --list) list=1 ;;
        *) sed -n '2,23p' "$0"; exit 2 ;;
        esac
        shift
    done
    if [ -n "$from" ]; then
        # shellcheck source=/dev/null # the app's own list
        . "$from/tests/screenshots/shots.sh"
        [ -n "$out" ] || { out=$from/docs/screenshots; mkdir -p "$out"; }
    fi
    [ -n "$out" ] || out=$repo/assets/screenshots
    if [ $list = 1 ]; then
        shot() { [[ $1 =~ ${only:-.} ]] && echo "$1.png"; return 0; }
        shots
        exit 0
    fi
    if [ $build = 1 ] && [ -n "$from" ]; then
        # the app, and what every picture is taken with
        (cd "$from" && cargo build --locked --target-dir target)
        local p
        for p in compositor panel liki; do (cd "$repo/packages/$p" && cargo build --locked); done
    elif [ $build = 1 ]; then
        local p features
        for p in compositor panel settings minos taskmanager events market calculator pictures installer lock agent-usage sarina liki player clipboard \
            colorpicker polkit; do
            # Sarina's window has its stand-in host (--demo) only with the demo feature
            if [ "$p" = sarina ]; then features=(--features demo); else features=(); fi
            (cd "$repo/packages/$p" && cargo build --locked "${features[@]}")
        done
        # the lock screen's test build (a stand-in password check) goes to a folder of its own, never mixed with the real one
        (cd "$repo/packages/lock" && cargo build --locked --features test-auth --target-dir "$repo/target/test-auth" --bin yggdrasil-lock)
        # the desktop's made-up NVIDIA card for the Task Manager (a stand-in libnvidia-ml.so.1)
        (cd "$data/nvml" && cargo build --locked)
    fi
    # (a sandbox ends with an error when a picture was not made: the other one's and the rest below are done all the same)
    local machine
    missing=0
    for machine in desktop laptop; do
        shot() { [[ $1 =~ ${only:-.} ]] && [ "$2" = "$machine" ] && echo "$1"; return 0; }
        [ -n "$(shots)" ] || continue
        if [ "${CI:-}" = true ]; then
            OUT=$out ONLY=$only APP=$from "$0" --inside "$machine" || missing=1
        else
            sandbox "$machine" "$out" "$only" "$from"
        fi
    done
    # the compositor writes quick, large PNGs: the same pixels again, smaller (about half), when Pillow is there
    shot() { [[ $1 =~ ${only:-.} ]] && [ -e "$out/$1.png" ] && echo "$out/$1.png"; return 0; }
    # shellcheck disable=SC2046 # one file name per line, none with a space
    python3 -I -c 'import sys; from PIL import Image
for f in sys.argv[1:]: Image.open(f).convert("RGB").save(f, optimize=True)' $(shots) 2>/dev/null || true
    return $missing
}

# bubblewrap: the host's programs and libraries read-only; a blank /home, /run, /tmp and /dev (so neither the desktop's runtime
# folder nor its buses are there); the repository at /run/ygg/src and the output folder at /run/ygg/out; no network, no input
# devices, no batteries; a made-up processor, memory, host name and accounts
sandbox() {
    local machine=$1 out=$2 only=$3 from=$4
    command -v bwrap >/dev/null || { echo "screenshots: needs bwrap (the bubblewrap package)" >&2; exit 2; }
    # what of the made-up computer is written for each sandbox: kernel files that change, and the cards' folders
    made=$(mktemp -d)
    trap 'rm -rf "$made"' EXIT
    local args=(
        --die-with-parent --new-session --unshare-all --hostname example-pc --clearenv
        --ro-bind / / --overlay-src /etc --tmp-overlay /etc --overlay-src /usr/share --tmp-overlay /usr/share --proc /proc --dev /dev
        --tmpfs /home --tmpfs /root --tmpfs /run --tmpfs /tmp
        --ro-bind "$repo" /run/ygg/src --bind "$out" /run/ygg/out
        --ro-bind "$data/proc/meminfo" /proc/meminfo
        --ro-bind "$data/etc/hostname" /etc/hostname --ro-bind "$data/etc/passwd" /etc/passwd --ro-bind "$data/etc/group" /etc/group
    )
    local d
    [ -n "${YGG_SHOT_FONTS:-}" ] && args+=(--ro-bind "$YGG_SHOT_FONTS" /run/ygg/fonts)
    [ -n "$from" ] && args+=(--ro-bind "$from" /run/ygg/app --setenv APP /run/ygg/app)
    for d in /var/tmp /media /mnt /srv /var/lib/AccountsService /sys/class/input; do [ -d "$d" ] && args+=(--tmpfs "$d"); done
    # the integration files of a new installation: the operating system's and Sarina's (copies), and this repository's own bar items.
    # The weather comes from a stand-in, and the Agents item is the one for the pictures
    local ours=$made/yggdrasil
    mkdir -p "$ours/integrations" "$ours/gpu-unlock" "$ours/icons" "$ours/wallpapers"
    cp "$data"/integrations/*.conf "$repo"/packages/{controllers/controllers,timer/timer,weather/weather}.conf \
        "$repo"/packages/{laptop/data/yggdrasil-osk,portal/data/screen-sharing,settings/data/yggdrasil-battery}.conf "$ours/integrations/"
    sed -i 's|^command = .*|command = /run/ygg/src/tests/screenshots/bin/standin weather|' "$ours/integrations/weather.conf"
    # the other files of this repository's packages in /usr/share/yggdrasil
    cp "$repo/packages/timer/timer-symbolic.svg" "$ours/icons/"
    cp "$repo/packages/settings/data/game-fixes.json" "$ours/"
    cp "$repo/packages/settings/data/gpu-unlock-supported.json" "$ours/gpu-unlock/supported.json"
    cp "$repo"/packages/wallpapers/*.{png,txt,day} "$ours/wallpapers/"
    # (each in place of this computer's, if it has any)
    args+=(--ro-bind "$ours" /usr/share/yggdrasil --ro-bind "$data/labyrinth" /usr/share/labyrinth
        --tmpfs /usr/share/wallpapers --ro-bind "$data/labyrinth/wallpapers" /usr/share/wallpapers/labyrinth
        --ro-bind "$data/etc/os-release" "$(readlink -f /etc/os-release)" --ro-bind "$data/etc/yggdrasil" /etc/yggdrasil)
    for d in /etc/labyrinth /etc/heimdall; do [ -d "$d" ] && args+=(--tmpfs "$d"); done
    # the system's Liki (the package's /usr/share/icons/Liki) made again inside from this repository (inside), whether or not this
    # computer has liki-icon-theme installed
    args+=(--tmpfs /usr/share/icons/Liki)
    # the apps that are installed: the few of this computer's that APPS names, and no others
    mkdir "$made/applications"
    for d in /usr/share/applications/*; do
        if [[ ${d##*/} =~ ^($APPS)$ ]]; then cp -L "$d" "$made/applications/"; fi
    done
    args+=(--ro-bind "$made/applications" /usr/share/applications)
    for d in /usr/local/share/applications /var/lib/flatpak /var/lib/snapd; do [ -d "$d" ] && args+=(--tmpfs "$d"); done
    # no batteries (a wireless mouse's would show its name; Settings' laptop battery comes from its fixture)
    args+=(--tmpfs /sys/class/power_supply)
    if [ "$machine" = laptop ]; then
        # no fan controller (Settings shows a laptop's own fans then), and a laptop's sensors
        [ -d /usr/lib/yggdrasil ] && args+=(--tmpfs /usr/lib/yggdrasil)
        args+=(--ro-bind "$data/laptop/hwmon" /sys/class/hwmon --ro-bind "$data/laptop/proc/cpuinfo" /proc/cpuinfo)
    else
        # made-up graphics instead of the real ones (tests/screenshots/drm: the processor's UHD Graphics 630 and a GeForce RTX
        # 2080 Ti, whose numbers come from the stand-ins for nvidia-smi and NVML: /dev has no NVIDIA nodes, so the real ones
        # find nothing) and an Intel Core i9-9900K. The kernel names a card's folder with colons, 0000:01:00.0, which no file may
        # have on Windows: the repository has underscores there
        local f i drm=$made/drm
        cp -a "$data/drm" "$drm"
        for f in "$drm"/.pci/*; do mv "$f" "$drm/.pci/$(basename "$f" | tr _ :)"; done
        for f in "$drm"/*/device; do ln -sfn "$(readlink "$f" | tr _ :)" "$f"; done
        args+=(--ro-bind "$drm" /sys/class/drm --ro-bind "$data/proc/cpuinfo" /proc/cpuinfo --ro-bind "$data/proc/uptime" /proc/uptime)
        # its temperature, its one disk, its sixteen threads at 4.7 GHz, and how busy they are (written inside: load)
        for i in {0..15}; do mkdir -p "$made/cpu/cpu$i/cpufreq" && echo 4700000 > "$made/cpu/cpu$i/cpufreq/scaling_cur_freq"; done
        for f in online possible present; do echo 0-15 > "$made/cpu/$f"; done
        mkdir "$made/load"
        touch "$made/load/stat" "$made/load/diskstats"
        args+=(--ro-bind "$data/hwmon" /sys/class/hwmon --ro-bind "$data/block" /sys/block --ro-bind "$made/cpu" /sys/devices/system/cpu
            --bind "$made/load" /run/ygg/load --ro-bind "$made/load/stat" /proc/stat --ro-bind "$made/load/diskstats" /proc/diskstats)
    fi
    # (the script is the sandbox's first process: what process 2 starts counts as the kernel's own, and the Task Manager leaves it out)
    bwrap "${args[@]}" --as-pid-1 --setenv PATH /usr/bin --setenv OUT /run/ygg/out --setenv ONLY "$only" --setenv REPO /run/ygg/src \
        /usr/bin/bash /run/ygg/src/scripts/screenshots.sh --inside "$machine" || missing=1
    rm -rf "$made"
}

# ------------------------------------------------------------------ the inside: compositor, panel, each app, each picture
inside() {
    local machine=$1 repo=${REPO:-$repo}
    local target=$repo/target data=$repo/tests/screenshots fixtures=$repo/packages/settings/tests/fixtures
    # global: the EXIT trap uses them
    work=$(mktemp -d /tmp/ygg-shots.XXXXXX)
    export HOME=/home/example USER=example LOGNAME=example LANG=en_US.UTF-8 TZ=${TZ:-America/Denver}
    if [ "${CI:-}" = true ]; then HOME=$work/home; fi
    mkdir -p "$HOME" "$work/run" "$work/bin" "$work/input"
    chmod 0700 "$work/run"
    cp -r "$data/home/." "$HOME/"
    # tags on some files, for Minos (git does not keep them)
    setfattr -n user.xdg.tags -v "Orange,To do" "$HOME/Documents/Trip plan.md"
    setfattr -n user.xdg.tags -v "Green" "$HOME/Documents/Budget 2026.ods"
    setfattr -n user.xdg.tags -v "Blue" "$HOME/Pictures/Morning lake.png"
    if [ -n "${APP:-}" ]; then
        # shellcheck source=/dev/null # the app's own list
        . "$APP/tests/screenshots/shots.sh"
        if [ -d "$APP/tests/screenshots/home" ]; then cp -r "$APP/tests/screenshots/home/." "$HOME/"; fi
    fi
    # extra fonts for the Font pages (YGG_SHOT_FONTS outside)
    if [ -d /run/ygg/fonts ]; then mkdir -p "$HOME/.local/share/fonts" && cp -r /run/ygg/fonts/. "$HOME/.local/share/fonts/"; fi
    # the operating system's wallpaper as the chosen one (the lock screen draws only a chosen wallpaper)
    local wall
    wall=$(sed -n 's/^wallpaper *= *//p' /usr/share/yggdrasil/integrations/*.conf 2>/dev/null | head -1) || true
    if [ -f "$wall" ]; then echo "$wall" > "$HOME/.config/yggdrasil/wallpaper"; fi
    # every app of this repository is installed (and the one the pictures are of), with the name, words and icon of its own launcher.
    # Without TryExec: Sarina's asks for a service that is not there
    local launcher
    mkdir -p "$HOME/.local/share/applications"
    for launcher in "$repo"/packages/*/*.desktop "$data"/applications/*.desktop ${APP:+"$APP"/*.desktop}; do
        # (an app has a window; the others are services that start by themselves)
        if [ -e "$launcher" ] && grep -q '^StartupWMClass=' "$launcher"; then
            sed '/^TryExec=/d' "$launcher" > "$HOME/.local/share/applications/${launcher##*/}"
        fi
    done
    # Liki as a new Labyrinth account has it (its appearance.conf says `icons = Liki`): the package's pack in /usr/share/icons/Liki
    # (in the sandbox only: CI's container keeps its own) and the account's own, the installed apps' logos, made by this build's
    # liki-build with a new account's shape and style (glyph, brand) and the account's accent, from this repository's logos
    export LIKI_BRAND_ICONS=$repo/packages/liki/share/brand-icons
    if [ "${CI:-}" != true ]; then
        "$target/debug/liki-build" --natives-only --out /usr/share/icons/Liki > /dev/null
        rm -f /usr/share/icons/Liki/icon-theme.cache
    fi
    env -u XDG_DATA_HOME -u XDG_CONFIG_HOME "$target/debug/liki-build" > /dev/null
    # programs found by name: the stand-ins, and this build's lock screen for Settings' lock screen previews
    local n
    for n in snapper systemctl heimdall-strip nmcli lsblk findmnt df; do ln -s "$data/bin/standin" "$work/bin/$n"; done
    # the desktop's GeForce RTX 2080 Ti: nvidia-smi for Fylgja, NVML (only for the Task Manager, LD_LIBRARY_PATH below)
    mkdir -p "$work/lib"
    if [ "$machine" = desktop ]; then
        ln -s "$data/bin/standin" "$work/bin/nvidia-smi"
        ln -s "$target/debug/libnvml_standin.so" "$work/lib/libnvidia-ml.so.1"
    fi
    ln -s "$target/debug/yggdrasil-lock" "$work/bin/yggdrasil-lock"
    # what Minos converts pictures with ("Convert to" is there only with it)
    ln -s "$target/debug/yggdrasil-pictures" "$work/bin/yggdrasil-pictures"
    # what is mounted there, for Minos: the disk, and Google Drive (as in Settings' system.json)
    export MINOS_MOUNTINFO=$data/proc/mountinfo
    mkdir -p "$HOME/Cloud/GoogleDrive"
    # the Agents item asks this stand-in instead of the assistant (outside PATH: nothing else finds it)
    mkdir -p "$work/agents"
    ln -s "$data/bin/standin" "$work/agents/sarina"
    export YGGDRASIL_AGENTS_SARINA=$work/agents/sarina
    export PATH=$work/bin:/usr/bin XDG_RUNTIME_DIR=$work/run XDG_CURRENT_DESKTOP=Yggdrasil XDG_SESSION_TYPE=wayland
    export LIBGL_ALWAYS_SOFTWARE=1 NO_AT_BRIDGE=1
    # how full the made-up disk is, for every program that asks (statvfs, tests/screenshots/nvml)
    if [ -e "$target/debug/libnvml_standin.so" ]; then export LD_PRELOAD=$target/debug/libnvml_standin.so; fi
    unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS
    export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$work/no-system-bus

    # a session bus of its own, with no services to start
    cat > "$work/bus.conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path=$work/bus</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
EOF
    /usr/bin/dbus-daemon --config-file="$work/bus.conf" --nofork > /dev/null 2>&1 &
    pids=($!)
    trap 'kill "${pids[@]}" 2>/dev/null || true; wait 2>/dev/null || true; rm -rf "$work"' EXIT
    until [ -S "$work/bus" ]; do pause 0.1; done
    export DBUS_SESSION_BUS_ADDRESS=unix:path=$work/bus

    "$target/debug/yggdrasil-compositor" --headless --size $SIZE > "$work/compositor.log" 2>&1 &
    pids+=($!)
    local i
    for i in $(seq 100); do ctl outputs > /dev/null 2>&1 && break; pause 0.1; done
    ctl outputs > /dev/null || { cat "$work/compositor.log"; exit 1; }
    local sock
    for sock in "$work"/run/wayland-*; do [[ $sock =~ /wayland-[0-9]+$ ]] && export WAYLAND_DISPLAY=${sock##*/}; done
    # the pointer itself is never in the picture (only what it does to what it is on)

    # the made-up computer's load (only the desktop sandbox has the folder)
    if [ -d /run/ygg/load ]; then
        load &
        pids+=($!)
    fi

    # an accessibility bus, as a desktop session has it, for `press` (nothing asks the apps anything until then)
    /usr/bin/env ATSPI_DBUS_IMPLEMENTATION=dbus-daemon "$(atspi at-spi-bus-launcher)" --launch-immediately > "$work/atspi.log" 2>&1 &
    pids+=($!)
    for i in $(seq 50); do a11y=$(a11y_address) && break; pause 0.1; done
    AT_SPI_BUS_ADDRESS=${a11y:-} "$(atspi at-spi2-registryd)" > "$work/registry.log" 2>&1 &
    pids+=($!)

    # an empty folder in place of /dev/input (YGGDRASIL_PANEL_INPUT): the panel never reads the computer's mice
    # made-up readings for quick settings (a debug build reads them: what plays, Wi-Fi networks, Bluetooth devices, sound)
    # (start_panel [COMMAND ARGS...]: what it is started through)
    start_panel() {
        YGGDRASIL_PANEL_INPUT=$work/input YGGDRASIL_PANEL_FIXTURE=$data/panel-fixture.json "$@" "$target/debug/yggdrasil-panel" > "$work/panel.log" 2>&1 &
        panel=$!
        pids+=("$panel")
        for i in $(seq 300); do ctl layers | grep -q yggdrasil-dock && break; pause 0.1; done
        ctl layers | grep -q yggdrasil-dock || { echo "the panel did not start:"; tail -20 "$work/panel.log"; exit 1; }
        pause 2
    }
    stop_panel() {
        kill "$panel" 2>/dev/null; wait "$panel" 2>/dev/null || true
        for i in $(seq 100); do ctl layers | grep -q yggdrasil-dock || break; pause 0.1; done
    }
    local panel
    start_panel env

    # each app starts from the same account: what it writes into its home folder goes to a layer that ends with it. (Not in CI's
    # container, which has no bubblewrap)
    local own=()
    [ "${CI:-}" = true ] || own=(/usr/bin/bwrap --dev-bind / / --overlay-src "$HOME" --tmp-overlay "$HOME" --die-with-parent)

    local failed=()
    shot() {
        local name=$1 m=$2 kind=$3
        shift 3
        local what=${1:-}
        [ "$m" = "$machine" ] && [[ $name =~ ${ONLY:-.} ]] || return 0
        echo "screenshots: $name"
        aside
        # the style: set before the app starts (the panel follows the file too), back to dark after the picture
        local style=dark
        [[ $name == *-light ]] && style=light
        sed -i "s/^style = .*/style = $style/" "$HOME/.config/yggdrasil/appearance.conf"
        [ $style = dark ] || pause 2
        # what the picture starts (all of it is ended after it), what `press` finds its buttons in, and whether it sent notifications
        local app=() reader=yggdrasil-panel notified=0
        case "$kind" in
        settings)
            # the Windows-style layout as Settings > Appearance > Layout writes it: the panel makes the taskbar, Settings its page
            if [[ $name == *-windows* ]]; then
                echo 'layout = windows' >> "$HOME/.config/yggdrasil/panel.conf"
                for i in $(seq 100); do ctl layers | grep -q yggdrasil-taskbar && break; pause 0.1; done
                pause 2
            fi
            local env=(YGGDRASIL_SETTINGS_FIXTURE="$fixtures/$2.json")
            [ -n "${3:-}" ] && env+=(YGGDRASIL_SETTINGS_SCROLL="$3")
            env "${env[@]}" "${own[@]}" "$target/debug/yggdrasil-settings" "$1" > "$work/$name.log" 2>&1 &
            app+=($!)
            reader=yggdrasil-settings ;;
        app)
            local prog=$1
            shift
            if [ -n "${APP:-}" ]; then prog=$APP/target/debug/$prog; else prog=$target/debug/$prog; fi
            if declare -F before_app > /dev/null; then before_app; fi
            local lib=()
            [ "${prog##*/}" != yggdrasil-taskmanager ] || lib=(LD_LIBRARY_PATH="$work/lib")
            # the installer runs on a medium that does not have the account it asks for
            local medium=()
            if [ "${prog##*/}" = yggdrasil-installer ] && [ ${#own[@]} -gt 0 ]; then
                grep -v "^$USER:" /etc/passwd > "$work/passwd"
                medium=(--ro-bind "$work/passwd" /etc/passwd)
            fi
            env "${lib[@]}" "${own[@]}" "${medium[@]}" "$prog" "$@" > "$work/$name.log" 2>&1 &
            app+=($!)
            reader=${prog##*/} ;;
        agora)
            # a sandbox in the sandbox: only this window has the made-up system's integration file and pacman
            local catalog=(--ro-bind "$data/agora/integrations" /usr/share/yggdrasil/integrations)
            [ "$1" != discover ] || catalog=()
            "${own[@]}" "${catalog[@]}" --setenv PATH "$data/agora/bin:$PATH" --setenv AGORA_PAGE "$1" \
                "$target/debug/agora" > "$work/$name.log" 2>&1 &
            app+=($!)
            reader=agora ;;
        panel)
            case "$1" in
            desktop) notifications ;;
            plain) ;;
            start) panel_call ToggleStart ;;
            calendar) panel_call ToggleCalendar ;;
            older)
                # the panel looks once, when it starts; only this one has the files of an older version, and an operating system that
                # says when it was taken
                stop_panel
                start_panel /usr/bin/bwrap --dev-bind / / --ro-bind "$data/older/integrations" /usr/share/yggdrasil/integrations \
                    --setenv YGGDRASIL_OLDER_ROOT "$data/older" --die-with-parent ;;
            fylgja)
                # the Notifications section lists them, once their pop-ups are gone
                if [ "$2" = 3 ]; then notifications; pause 10; fi
                panel_call ShowFylgja u "$2" ;;
            taskbar)
                # Settings > Appearance > Layout, Windows-style, as Settings writes it; unlocked, so its menu offers the edges
                printf 'layout = windows\ntaskbar_edge = %s\ntaskbar_locked = no\n' "$2" >> "$HOME/.config/yggdrasil/panel.conf"
                for i in $(seq 100); do ctl layers | grep -q yggdrasil-taskbar && break; pause 0.1; done
                pause 2
                case "${3:-}" in
                start) panel_call ToggleStart ;;
                quick) panel_call ToggleQuickSettings; pause 2 ;;
                centre-*)
                    # Do not disturb by hand, or a Focus started now for 25 minutes (as the notification centre writes them), so
                    # the notifications sent next stay in the list without popping up
                    local now
                    printf -v now '%(%s)T' -1
                    if [ "$3" = centre-focus ]; then
                        printf 'notify_dnd = yes\nnotify_dnd_until = %s\n' $((now + 25 * 60)) >> "$HOME/.config/yggdrasil/panel.conf"
                    else
                        echo 'notify_dnd = yes' >> "$HOME/.config/yggdrasil/panel.conf"
                    fi
                    pause 1
                    centre_notifications
                    pause 1
                    # in the Windows-style layout the calendar is in the notification centre
                    panel_call ToggleCalendar
                    pause 2 ;;
                esac ;;
            esac ;;
        tiled)
            # as the Tiling switch beside the layout cards writes it
            echo 'default = tiling' > "$HOME/.config/yggdrasil/workspaces.conf"
            if [ "$1" = windows ]; then
                echo 'layout = windows' >> "$HOME/.config/yggdrasil/panel.conf"
                for i in $(seq 100); do ctl layers | grep -q yggdrasil-taskbar && break; pause 0.1; done
            fi
            pause 2
            local n=0
            for i in "minos|$HOME/Pictures" "yggdrasil-settings|appearance" "yggdrasil-pictures|$HOME/Pictures/Morning lake.png"; do
                env YGGDRASIL_SETTINGS_FIXTURE="$fixtures/system.json" "${own[@]}" "$target/debug/${i%%|*}" "${i#*|}" > "$work/$name-$n.log" 2>&1 &
                app+=($!)
                n=$((n + 1))
                for _ in $(seq 300); do [ "$(ctl windows | wc -l)" = $n ] && break; pause 0.1; done
                pause 1
            done
            [ "$(ctl windows | wc -l)" = 3 ] || { echo "screenshots: $name: not three windows"; tail -20 "$work/$name"-*.log; return 1; } ;;
        lock)
            # only the test-auth build checks the password against this variable (any other asks PAM): refuse anything else
            grep -qa YGGDRASIL_LOCK_TEST_PASSWORD "$target/test-auth/debug/yggdrasil-lock" || { echo "not a test-auth lock" >&2; return 1; }
            [ -z "$what" ] || echo "design = $what" > "$HOME/.config/yggdrasil/lock.conf"
            YGGDRASIL_LOCK_TEST_PASSWORD=example "$target/test-auth/debug/yggdrasil-lock" > "$work/$name.log" 2>&1 &
            app+=($!) ;;
        greeter)
            # as on the login screen: no home folder of an account, no greeter.conf of this computer
            printf 'design = %s\n' "$1" > "$work/greeter.conf"
            env GREETER_CONF="$work/greeter.conf" YGGDRASIL_GREETER_USERS="example:Example User" \
                "$target/debug/yggdrasil-greeter" > "$work/$name.log" 2>&1 &
            app+=($!) ;;
        player)
            "${own[@]}" "$target/debug/yggdrasil-player" "$data/films/Evening hills.mp4" > "$work/$name.log" 2>&1 &
            app+=($!) ;;
        words)
            # the words in a picture, with stand-ins for Tesseract and its box (only this window finds them)
            mkdir -p "$work/words"
            ln -sf "$data/bin/standin" "$work/words/tesseract"
            ln -sf "$data/bin/standin" "$work/words/bwrap"
            env PATH="$work/words:$PATH" "${own[@]}" "$target/debug/yggdrasil-pictures" "$data/words/Trail sign.jpg" > "$work/$name.log" 2>&1 &
            app+=($!) ;;
        clipboard)
            "$target/debug/yggdrasil-clipboard" daemon > "$work/$name-daemon.log" 2>&1 &
            app+=($!)
            pause 2
            for i in "Pick up the cake on Saturday" "https://artifextech.sh" "cargo build --locked" "Dentist, Tuesday at 15:00"; do
                /usr/bin/wl-copy -- "$i"
                pause 1
            done
            "$target/debug/yggdrasil-clipboard" > "$work/$name.log" 2>&1 &
            app+=($!) ;;
        colorpicker | ruler)
            local tool=()
            if [ "$kind" = ruler ]; then
                tool=(--ruler)
                "${own[@]}" "$target/debug/yggdrasil-calculator" > "$work/$name-below.log" 2>&1 &
            else
                "${own[@]}" "$target/debug/yggdrasil-pictures" "$HOME/Pictures/Evening hills.png" > "$work/$name-below.log" 2>&1 &
            fi
            app+=($!)
            for i in $(seq 300); do [ -n "$(ctl windows)" ] && break; pause 0.1; done
            pause 3
            "$target/debug/yggdrasil-colorpicker" "${tool[@]}" > "$work/$name.log" 2>&1 &
            app+=($!)
            for i in $(seq 100); do ctl layers | grep -q yggdrasil-colorpicker && break; pause 0.1; done
            ctl layers | grep -q yggdrasil-colorpicker || { echo "screenshots: $name did not open:"; tail -20 "$work/$name.log"; return 1; } ;;
        password)
            # what the agent tells the box for Agora's helper (packages/polkit/src/agent.rs); its input stays open
            mkfifo "$work/$name.in"
            local ask
            exec {ask}<> "$work/$name.in"
            "$target/debug/yggdrasil-polkit" --dialog <&"$ask" > "$work/$name.log" 2>&1 &
            app+=($!)
            printf '%s\n' '{"t":"begin","kind":"admin","message":"Authentication is required to install, remove, or update software","action_id":"org.yggdrasil.agora.packages","user":"example","program":"/usr/lib/agora/pkg-root","command_line":"/usr/lib/agora/pkg-root 1000 pacman -S -- inkscape"}' \
                '{"t":"prompt","text":"Password: ","echo":false}' >&"$ask"
            exec {ask}>&- ;;
        term)
            # Labyrinth's Ghostty (its GTK settings: the dark style, the window buttons at the left) and fastfetch, whose
            # config finds the logo in the account's folder; bash's prompt is the account's .bashrc (Arch's /etc/skel/.bashrc)
            mkdir -p "$HOME/.config/ghostty" "$HOME/.config/gtk-4.0" "$HOME/.config/fastfetch"
            cp "$data/ghostty/config" "$data/ghostty/labyrinth.css" "$HOME/.config/ghostty/"
            cp "$data/ghostty/gtk-settings.ini" "$HOME/.config/gtk-4.0/settings.ini"
            cp "$data/fastfetch/labyrinth.txt" "$HOME/.config/fastfetch/"
            sed "s|@LOGO@|$HOME/.config/fastfetch/labyrinth.txt|" "$data/fastfetch/config.jsonc" > "$HOME/.config/fastfetch/config.jsonc"
            /usr/bin/ghostty > "$work/$name.log" 2>&1 &
            app+=($!) ;;
        esac
        if [ "$kind" = settings ] || [ "$kind" = app ] || [ "$kind" = agora ] || [ "$kind" = term ] ||
            [[ $kind =~ ^(greeter|player|words|clipboard|password)$ ]]; then
            for i in $(seq 300); do [ -n "$(ctl windows)" ] && break; kill -0 "${app[-1]}" 2>/dev/null || break; pause 0.1; done
            [ -n "$(ctl windows)" ] || { echo "screenshots: $name opened no window:"; tail -20 "$work/$name.log"; return 1; }
        elif [ "$kind" = lock ]; then
            for i in $(seq 300); do [ "$(ctl lock | head -1)" = locked ] && break; pause 0.1; done
            # it draws once the wallpaper is read and blurred (seconds in a debug build): black until then
            pause 8
        fi
        # (`was`: where the window stood before a `window` step; `moved`: the pointer is somewhere on the screen)
        local action step words was='' moved=0 missed=''
        IFS=';' read -ra action <<< "${ACTIONS[$name]:-}"
        # the page laid out and its data read before anything is clicked
        [ ${#action[@]} = 0 ] || pause 4
        for step in "${action[@]}"; do
            read -ra words <<< "$step"
            set -- "${words[@]}"
            case "${1:-}" in
            '') ;;
            wait) pause "$2" ;;
            window)
                was=$(ctl clients | head -1 | cut -f1,4,5 | tr 'x,\t' ' ')
                ctl place "${was%% *}" "$2" "$3" "$4" "$5" > /dev/null ;;
            draw) moved=1 && shift && draw "$@" ;;
            agents-demo) agents_demo ;;
            press) shift && press "$reader" "$*" ;;
            names) walk "$reader" --states ;;
            # the pointer is put near and moved there by the virtual mouse (a program sees it arrive), then clicked
            tap) moved=1 && arrive "$2" "$3" && pause 0.3 && ctl click > /dev/null ;;
            hover) moved=0 && arrive "$2" "$3" ;;
            pointer) moved=1 && ctl "$@" > /dev/null ;;
            *) ctl "$@" > /dev/null ;;
            esac || { missed=$step; break; }
            pause 0.5
        done
        if [ -n "$missed" ]; then
            echo "screenshots: $name: \"${missed# }\" failed, no picture" >&2
            failed+=("$name")
        else
            [ $moved = 0 ] || aside
            steady "${OUT:?}/$name.png"
        fi

        # back to the plain desktop for the next one. What the panel itself opened is closed as a person closes it
        case "$kind $what" in
        lock*)
            # killing a lock leaves the screen locked
            ctl type example > /dev/null
            ctl key Return > /dev/null
            wait "${app[@]}" 2>/dev/null || true
            rm -f "$HOME/.config/yggdrasil/lock.conf"
            [ "$(ctl lock | head -1)" = unlocked ] || { echo "screenshots: the lock screen did not unlock" >&2; return 1; } ;;
        tiled*) rm -f "$HOME/.config/yggdrasil/workspaces.conf" ;;
        "panel start") panel_call ToggleStart ;;
        "panel calendar") panel_call ToggleCalendar ;;
        "panel fylgja") ctl key escape > /dev/null ;;
        # a card that a step opened: a click beside it closes it (the next picture's click on the bar would otherwise only do that)
        "panel plain") [ -z "${ACTIONS[$name]:-}" ] || { ctl pointer 400 500 > /dev/null && ctl click > /dev/null; } ;;
        esac
        # a window goes back to its own place first: the compositor opens the program's next one where its last one was
        # shellcheck disable=SC2086 # the window's number, place and size
        if [ -n "$was" ]; then ctl place $was > /dev/null && pause 0.5; fi
        # whatever the picture started is ended, whatever it was
        if [ ${#app[@]} -gt 0 ]; then
            kill "${app[@]}" 2>/dev/null || true
            wait "${app[@]}" 2>/dev/null || true
        fi
        # the style and the layout of the account (a taskbar's menus go with it)
        sed -i "s/^style = .*/style = dark/" "$HOME/.config/yggdrasil/appearance.conf"
        if [ -e "$HOME/.config/yggdrasil/panel.conf" ]; then
            sed -i '/^layout =/d; /^taskbar_/d; /^notify_dnd/d' "$HOME/.config/yggdrasil/panel.conf"
        fi
        # notifications stay in the panel's list, and an older version's notice is its own: a new panel for the next picture
        if [ "$notified" = 1 ] || [ "$what" = older ]; then
            stop_panel
            rm -f "$HOME/.local/state/yggdrasil/notifications.json" "$work/run/yggdrasil-older-said"
            start_panel env
        fi
        for i in $(seq 100); do [ -z "$(ctl windows)" ] && ctl layers | grep -q yggdrasil-dock && break; pause 0.1; done
        [ -z "$(ctl windows)" ] || { echo "screenshots: $name left a window open: $(ctl windows)" >&2; return 1; }
        pause 1
    }
    shots
    [ ${#failed[@]} = 0 ] || { echo "screenshots: not made: ${failed[*]}" >&2; exit 1; }
}

ctl() { "$target/debug/yggdrasil-compositor" ctl "$@"; }
# the pointer where nothing reacts to it: under every window and between the tiles, above the taskbar, right of the dock
aside() { ctl pointer 1500 1027 > /dev/null; }
# the pointer comes to a place by a step of the virtual mouse, which a program sees as motion
arrive() { ctl pointer $(($1 - 14)) $(($2 - 10)) > /dev/null && ctl pointer-move 14 10 > /dev/null; }

# at-spi2-core's programs, wherever the system keeps them; the accessibility bus's address
atspi() {
    local d
    for d in /usr/lib /usr/libexec /usr/lib/at-spi2-core; do [ ! -x "$d/$1" ] || { echo "$d/$1"; return; }; done
    echo "$1"
}
session_bus() { /usr/bin/busctl --address="$DBUS_SESSION_BUS_ADDRESS" "$@"; }
a11y_address() {
    session_bus call org.a11y.Bus /org/a11y/bus org.a11y.Bus GetAddress 2> /dev/null | sed -n 's/^s "\(.*\)"$/\1/p' | grep .
}
# walk PROGRAM [WORDS...]: tests/a11y/walk_atspi.py on that program, again until it is there and has what is asked for. A program
# describes its window only while a screen reader is there
walk() {
    local _ missing=1
    session_bus set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
    for _ in $(seq 40); do
        if AT_SPI_BUS_ADDRESS=$(a11y_address) python3 -I "$repo/tests/a11y/walk_atspi.py" "$@" 2> "$work/walk.log"; then
            missing=0
            break
        fi
        pause 0.25
    done
    [ $missing = 0 ] || cat "$work/walk.log" >&2
    session_bus set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b false
    return $missing
}
# press PROGRAM NAME [@ PART]; "NAME*" is the first one whose name begins so
press() {
    local name=${2%% @ *} part=()
    [ "$name" = "$2" ] || part=("${2##* @ }")
    if [[ $name == *\* ]]; then
        name=$(walk "$1" | grep -F -m 1 " \"${name%\*}" | cut -d '"' -f 2) || { echo "nothing begins with ${2%\*}" >&2; return 1; }
    fi
    walk "$1" --press "$name" "${part[@]}"
}

# a line drawn by hand: the virtual mouse's button held from the first point through the others (the last bit of each way is a
# step of the mouse itself, which a program sees as motion; the pauses are for a program that looks at the button once per frame)
draw() {
    arrive "$1" "$2"
    pause 0.3
    ctl press > /dev/null
    pause 0.3
    shift 2
    while [ $# -gt 1 ]; do
        ctl pointer $(($1 - 1)) "$2" > /dev/null
        ctl pointer-move 1 0 > /dev/null
        shift 2
    done
    pause 0.3
    ctl release > /dev/null
}
# sleep without starting a program (a `sleep` would show in Fylgja's top apps and the Task Manager)
pause() { read -rt "$1" <> <(:) || true; }
panel_call() { session_bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel "$@" > /dev/null; }

# the desktop's load in place of this computer's, until the pictures are made: the processor and its disk a little busy. Each file is
# written over in one piece of the same length, so a reader never finds half of it
load() {
    local i p n=0 cpus=('' {0..15}) wave=(15 17 20 18 14 16 21 23 19 15 14 16) busy=() idle=() stat reads=0 writes=0 ms=0
    for i in {0..16}; do busy[i]=0 idle[i]=0; done
    while :; do
        stat=
        for i in {0..16}; do
            p=${wave[(n / 8 + i) % 12]}
            busy[i]=$((busy[i] + p)) idle[i]=$((idle[i] + 100 - p))
            printf -v stat '%scpu%s %012d 0 0 %012d 0 0 0 0 0 0\n' "$stat" "${cpus[i]}" "${busy[i]}" "${idle[i]}"
        done
        p=${wave[n / 8 % 12]} reads=$((reads + p * 90)) writes=$((writes + p * 160)) ms=$((ms + p)) n=$((n + 1))
        printf '%s' "$stat" 1<> /run/ygg/load/stat
        printf '259 0 nvme0n1 0 0 %012d 0 0 0 %012d 0 0 %012d 0\n' $reads $writes $ms 1<> /run/ygg/load/diskstats
        pause 0.25
    done
}

# made-up notifications, each "APP|ICON|TITLE|TEXT" (their pop-ups go after 8 s; the Notification Center keeps them). Their times are
# written as the bar's clock is
notify() {
    local n app icon title body
    notified=1
    for n in "$@"; do
        IFS='|' read -r app icon title body <<< "$n"
        session_bus call org.freedesktop.Notifications /org/freedesktop/Notifications \
            org.freedesktop.Notifications Notify "susssasa{sv}i" "$app" 0 "$icon" "$title" "$body" 0 0 8000 > /dev/null
    done
}
# a few for the desktop picture, and more for the notification centre: two apps' groups with more than their newest, as
# "N more notifications"
notifications() {
    notify "Weather|yggdrasil-weather|Rain tomorrow morning|80% chance of rain between 07:00 and 11:00." "Agora|agora|Updates installed|12 apps were updated." \
        "Vivaldi|vivaldi|Dentist|Tomorrow at 15:00"
}
centre_notifications() {
    notifications
    notify "Vivaldi|vivaldi|Team meeting|In 1 hour, room 2" "Agora|agora|Downloads finished|2 apps were installed." \
        "Vivaldi|vivaldi|Lunch with the team|Tomorrow at 12:00" "Agora|agora|Restart to finish the update|Your computer was updated."
}

# the Agents item's made-up agents: Claude's limits (a fresh cached reading and a made-up sign-in, so nothing is asked of
# Anthropic), two Claude Code sessions named after processes that run during the pictures (so they count as running), and the
# assistant's fleet (the stand-in prints it): the assistant idle, one agent with a limit, one whose record is old
agents_demo() {
    local now sess=$HOME/.claude/sessions state=$HOME/.local/state/agents-demo
    printf -v now '%(%s)T' -1
    mkdir -p "$sess" "$HOME/.cache/yggdrasil/agent-usage" "$state"
    printf '{"claudeAiOauth":{"accessToken":"made-up","expiresAt":%s}}\n' $(((now + 86400) * 1000)) > "$HOME/.claude/.credentials.json"
    printf '{"fetched_at":%s,"payload":{"seven_day":{"utilization":38,"resets_at":%s},"five_hour":{"utilization":64,"resets_at":%s}}}\n' \
        "$now" $((now + 4 * 86400)) $((now + 7200)) > "$HOME/.cache/yggdrasil/agent-usage/claude.json"
    utc() { TZ=UTC printf "%(%Y-%m-%dT%H:%M:%SZ)T" "$1"; }
    printf '{"agents":[{"id":"codex","name":"Codex","ready":true,"stale":false,"updatedAt":"%s","limits":[{"label":"Weekly","percentUsed":23,"resetsAt":"%s"}],"statusText":""},{"id":"gemini","name":"Gemini","ready":true,"stale":true,"updatedAt":"%s","limits":[],"statusText":"no limit data"}],"self":{"id":"sarina","name":"Sarina","running":true,"lastActive":"%s"}}\n' \
        "$(utc $((now - 240)))" "$(utc $((now + 3 * 86400)))" "$(utc $((now - 3 * 3600)))" "$(utc $((now - 1500)))" > "$state/fleet.json"
    # a stand-in for the Claude desktop app's tray icon, which the Agents item stands in for: its entries go onto the card
    python3 "$repo/tests/tools/fake_sni.py" 300 app > "$work/fake-app.log" 2>&1 &
    pids+=($!)
    local pid status name ago st
    for pid in "${pids[@]:0:2}"; do
        if [ "$pid" = "${pids[0]}" ]; then status=busy name=photo-site ago=20; else status=idle name=trip-planner ago=840; fi
        read -r -a st < "/proc/$pid/stat"
        printf '{"pid":%s,"procStart":"%s","status":"%s","name":"%s","updatedAt":%s,"kind":"interactive"}\n' \
            "$pid" "${st[21]}" "$status" "$name" $(((now - ago) * 1000)) > "$sess/$pid.json"
    done
}

# the picture once it has stopped changing (two copies a second apart alike), after at least two seconds
steady() {
    local file=$1 a=$work/a.png b=$work/b.png i
    pause 2
    ctl screenshot HEADLESS-1 "$a" > /dev/null
    for i in $(seq 15); do
        pause 1
        ctl screenshot HEADLESS-1 "$b" > /dev/null
        [ "$(cksum < "$a")" = "$(cksum < "$b")" ] && break
        mv "$b" "$a"
    done
    cp "$a" "$file"
}

if [ "${1:-}" = --inside ]; then
    target=$repo/target
    [ -n "${REPO:-}" ] && target=$REPO/target
    inside "$2"
else
    outside "$@"
fi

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
# laptop's sensors and, for the desktop, an Intel Core i9-9900K and its graphics (tests/screenshots/drm: UHD Graphics 630 and a
# GeForce RTX 2080 Ti, made-up numbers through stand-ins for nvidia-smi and NVML, tests/screenshots/nvml); Settings' pages get theirs from its fixtures (packages/settings/tests/fixtures: system.json, laptop.json,
# wifi.json, peripherals.json, displays-single.json). Two sandboxes are made, a
# desktop computer and a laptop (a battery, no fan controller). The icons are Liki, made in the sandbox by this build's liki-build.
#
# An app's own tests/screenshots/shots.sh is bash, read by this script after its own list: it defines shots() (`shot NAME desktop
# app PROGRAM [ARGS...]`, the program from the checkout's target/debug) and sets ACTIONS=(...); a before_app() in it runs in the
# sandbox before each app starts (clear its state, export what it reads). The files in its tests/screenshots/home are put into the
# account's home folder; the checkout is /run/ygg/app in the sandbox ($APP).
#
# YGG_SHOT_FONTS=DIR adds the font files in DIR (the account's own fonts inside), for the Font pages' pictures on a computer
# that does not have the fonts to choose from installed (Labyrinth's font packages, unpacked).
#
# Needs bwrap (bubblewrap), dbus-daemon and busctl; for the fastfetch picture ghostty and fastfetch, for the player VLC's plugins,
# for the clipboard wl-clipboard, for the colour picker grim. In CI (CI=true,
# already a throw-away container) it runs without bwrap.
set -euo pipefail

repo=$(cd "$(dirname "$0")/.." && pwd)
data=$repo/tests/screenshots
fixtures=$repo/packages/settings/tests/fixtures
SIZE=1920x1080

# ------------------------------------------------------------------ the pictures
# shot NAME MACHINE KIND ARGS...
#   settings PAGE FIXTURE [SCROLL]   yggdrasil-settings PAGE with packages/settings/tests/fixtures/FIXTURE.json (scrolled SCROLL px)
#   app PROGRAM [ARGS...]            one of target/debug's programs as a window
#   agora PAGE                       Agora on PAGE (AGORA_PAGE) of a made-up system: its catalog and what is installed there are in
#                                    tests/screenshots/agora (`app agora` shows the catalog of the system the script runs on)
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
# and what to do in the window before the picture, ";" between the steps: `tap X Y` (a click there), `wait S` (seconds), `window X Y
# W H` (the app's window there, at that size), `draw X Y X Y...` (the button held from the first point through the others) or any
# compositor control command (`yggdrasil-compositor ctl`, e.g. `type TEXT`); `agents-demo` writes the Agents item's made-up agents
declare -A ACTIONS=(
    [settings-shortcuts-keys]="pointer 1404 371; click; wait 1"
    [settings-cooling-curves]="tap 1408 237"
    [settings-peripherals-lighting-effect]="tap 1375 416; wait 1; tap 1344 562; wait 2"
    [settings-network-before-signin]="pointer 1088 600; scroll 250; wait 1; scroll 250; wait 2"
    [settings-peripherals-lighting-colour]="tap 1427 244; wait 1; tap 1427 334; wait 2"
    [settings-displays-connect]="tap 1407 525"
    [settings-storage-cleanup-ask]="tap 1424 837; wait 2"
    [settings-storage-cleanup-big]="tap 1412 666; wait 1"
    [settings-storage-cleanup-system]="pointer 1100 600; wheel 30; wait 2"
    [settings-lock-screen-designs]="wait 30"
    [settings-restore-once]="tap 1402 543; wait 2"
    [lock-screen]="key Left; wait 3"
    [lock-screen-mist]="key Left; wait 3"
    [settings-wallpaper]="wait 30"
    [settings-font]="wait 20"
    [settings-fonts-installed]="wait 20"
    [taskmanager-processes]="tap 700 503; wait 1"
    [taskmanager]="wait 3; tap 533 504; wait 5"
    [taskmanager-disk]="tap 520 360; pointer 960 940; wait 1"
    [taskmanager-narrow]="window 640 220 640 680; wait 1; tap 700 503; wait 1"
    [taskmanager-tree]="tap 605 859; wait 1; tap 432 257; wait 1; tap 560 546; wait 1"
    [events-security]="tap 1100 395; wait 2"
    [events-problems]="pointer 960 820; wait 1"
    [minos-privacy-menu]="pointer 900 322; click right; wait 3"
    [calculator]="type 1299*12"
    [calculator-scientific]="window 370 200 1180 680; wait 1; type 1299*12; key return; wait 1; key escape; type sqrt(2)*sin(30)+3^4"
    [settings-software-update-available]="tap 816 389; wait 2"
    [settings-software-update-history]="tap 806 531; wait 3; tap 795 264; wait 2"
    [settings-network-heimdall]="tap 1435 328; wait 4; scroll 200; wait 1; scroll 200; wait 1; scroll 200; wait 1; scroll 150; wait 2"
    [agents]="agents-demo; wait 70; tap 1605 14; wait 3"
    [agents-sarina]="agents-demo; wait 70; tap 1605 14; wait 3; tap 1742 92; wait 2"
    [minos-tags]="pointer 657 392; click right; wait 1; pointer 690 789; wait 1"
    [minos-convert]="pointer 657 354; click right; wait 1; pointer 700 739; wait 1"
    [minos-actions]="tap 657 354; key ctrl+shift+p; wait 1; type co; wait 1; key Down; wait 1"
    [pictures-text]="key t; wait 3; pointer 860 480; press; pointer 900 500; pointer 1100 560; release; wait 1"
    [minos-go-to-folder]="key ctrl+k; wait 2"
    [minos-go-to-folder-light]="key ctrl+k; wait 2; type doc; wait 1"
    [minos-top]="tap 657 354"
    [minos-top-light]="tap 657 354; tap 1224 251; wait 1; tap 1225 322; wait 1"
    [minos-properties]="tap 657 354; key alt+Return; wait 2"
    [minos-settings]="tap 461 157; wait 1; tap 483 427; wait 2"
    [settings-cloud-drives-add]="tap 769 567; wait 2; tap 940 617; wait 1"
    [settings-cloud-drive-page]="tap 1435 335; wait 2"
    [settings-report-problem]="wait 2; pointer 1100 600; scroll 400; wait 1; scroll 400; wait 2; tap 1394 758; wait 2; type No sound after the computer wakes up from sleep.; wait 1; tap 773 709; wait 12"
    [taskbar-menu]="pointer 1320 1056; click right; wait 1"
    [quick-settings-wifi]="tap 1649 750; wait 2"
    [login-screen]="wait 5"
    [player]="key Right; key Right; key Right; key space; wait 1; pointer 960 500; pointer-move 10 10"
    [clipboard]="pointer 300 900; wait 1"
    [screen-ruler]="pointer 890 610; wait 1"
    [colour-picker]="pointer 1101 400; pointer-move 14 10; wait 1"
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
    shot settings-cooling-curves        desktop settings power:cooling system 700
    shot settings-appearance            desktop settings appearance system
    shot settings-appearance-layout     desktop settings appearance system 294
    shot settings-appearance-dock       desktop settings appearance:dock system
    shot settings-appearance-taskbar-windows desktop settings appearance:taskbar system
    shot settings-font                  desktop settings appearance:font system
    shot settings-font-text             desktop settings appearance:font-text system
    shot settings-font-code             desktop settings appearance:font-code system
    shot settings-fonts-installed       desktop settings appearance:font system 420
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
    # (last: the next window would open as narrow as this one was left)
    shot taskmanager-narrow             desktop app yggdrasil-taskmanager --demo
    shot events                         desktop app yggdrasil-events --demo
    shot events-security                desktop app yggdrasil-events --demo security
    shot events-setup-light             desktop app yggdrasil-events --demo setup
    shot events-problems                desktop app yggdrasil-events --demo problems
    shot sarina                         desktop app yggdrasil-sarina --demo
    shot sarina-notes                   desktop app yggdrasil-sarina --demo notes
    shot sarina-notes-light             desktop app yggdrasil-sarina --demo notes
    shot marketplace                    desktop app agora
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
    local machine
    for machine in desktop laptop; do
        shot() { [[ $1 =~ ${only:-.} ]] && [ "$2" = "$machine" ] && echo "$1"; return 0; }
        [ -n "$(shots)" ] || continue
        if [ "${CI:-}" = true ]; then
            OUT=$out ONLY=$only APP=$from "$0" --inside "$machine"
        else
            sandbox "$machine" "$out" "$only" "$from"
        fi
    done
    # the compositor writes quick, large PNGs: the same pixels again, smaller (about half), when Pillow is there
    shot() { [[ $1 =~ ${only:-.} ]] && echo "$out/$1.png"; return 0; }
    # shellcheck disable=SC2046 # one file name per line, none with a space
    python3 -I -c 'import sys; from PIL import Image
for f in sys.argv[1:]: Image.open(f).convert("RGB").save(f, optimize=True)' $(shots) 2>/dev/null || true
}

# bubblewrap: the host's programs and libraries read-only; a blank /home, /run, /tmp and /dev (so neither the desktop's runtime
# folder nor its buses are there); the repository at /run/ygg/src and the output folder at /run/ygg/out; no network, no input
# devices, no batteries; a made-up processor, memory, host name and accounts
sandbox() {
    local machine=$1 out=$2 only=$3 from=$4
    command -v bwrap >/dev/null || { echo "screenshots: needs bwrap (the bubblewrap package)" >&2; exit 2; }
    local args=(
        --die-with-parent --new-session --unshare-all --hostname example-pc --clearenv
        --ro-bind / / --proc /proc --dev /dev
        --tmpfs /home --tmpfs /root --tmpfs /run --tmpfs /tmp
        --ro-bind "$repo" /run/ygg/src --bind "$out" /run/ygg/out
        --ro-bind "$data/proc/meminfo" /proc/meminfo
        --ro-bind "$data/etc/hostname" /etc/hostname --ro-bind "$data/etc/passwd" /etc/passwd --ro-bind "$data/etc/group" /etc/group
    )
    local d
    [ -n "${YGG_SHOT_FONTS:-}" ] && args+=(--ro-bind "$YGG_SHOT_FONTS" /run/ygg/fonts)
    [ -n "$from" ] && args+=(--ro-bind "$from" /run/ygg/app --setenv APP /run/ygg/app)
    for d in /var/tmp /media /mnt /srv /var/lib/AccountsService /sys/class/input; do [ -d "$d" ] && args+=(--tmpfs "$d"); done
    # this repository's own bar items for the pictures (the Agents item), beside the system's
    [ -d /usr/share/yggdrasil/integrations ] && args+=(--overlay-src /usr/share/yggdrasil/integrations --overlay-src "$data/integrations"
        --ro-overlay /usr/share/yggdrasil/integrations)
    # the system's Liki (the package's /usr/share/icons/Liki) made again inside from this repository (inside), whether or not this
    # computer has liki-icon-theme installed: the icon folder over a throw-away layer, its Liki an empty folder
    args+=(--overlay-src /usr/share/icons --tmp-overlay /usr/share/icons --tmpfs /usr/share/icons/Liki)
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
        drm=$(mktemp -d)
        trap 'rm -rf "$drm"' EXIT
        cp -a "$data/drm/." "$drm"
        local f
        for f in "$drm"/.pci/*; do mv "$f" "$drm/.pci/$(basename "$f" | tr _ :)"; done
        for f in "$drm"/*/device; do ln -sfn "$(readlink "$f" | tr _ :)" "$f"; done
        args+=(--ro-bind "$drm" /sys/class/drm --ro-bind "$data/proc/cpuinfo" /proc/cpuinfo --ro-bind "$data/proc/uptime" /proc/uptime)
    fi
    bwrap "${args[@]}" --setenv PATH /usr/bin --setenv OUT /run/ygg/out --setenv ONLY "$only" --setenv REPO /run/ygg/src \
        /usr/bin/bash /run/ygg/src/scripts/screenshots.sh --inside "$machine"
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
    # an installed program has the name and the words that this repository's launcher gives it, not the installed package's
    local launcher
    mkdir -p "$HOME/.local/share/applications"
    for launcher in "$repo"/packages/*/*.desktop; do
        if [ -e "/usr/share/applications/${launcher##*/}" ]; then cp "$launcher" "$HOME/.local/share/applications/"; fi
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
    for n in snapper systemctl heimdall-strip; do ln -s "$data/bin/standin" "$work/bin/$n"; done
    # the desktop's GeForce RTX 2080 Ti: nvidia-smi for Fylgja, NVML (only for the Task Manager, LD_LIBRARY_PATH below)
    mkdir -p "$work/lib"
    if [ "$machine" = desktop ]; then
        ln -s "$data/bin/standin" "$work/bin/nvidia-smi"
        ln -s "$target/debug/libnvml_standin.so" "$work/lib/libnvidia-ml.so.1"
    fi
    ln -s "$target/debug/yggdrasil-lock" "$work/bin/yggdrasil-lock"
    # what Minos converts pictures with ("Convert to" is there only with it)
    ln -s "$target/debug/yggdrasil-pictures" "$work/bin/yggdrasil-pictures"
    # the Agents item asks this stand-in instead of the assistant (outside PATH: nothing else finds it)
    mkdir -p "$work/agents"
    ln -s "$data/bin/standin" "$work/agents/sarina"
    export YGGDRASIL_AGENTS_SARINA=$work/agents/sarina
    export PATH=$work/bin:/usr/bin XDG_RUNTIME_DIR=$work/run XDG_CURRENT_DESKTOP=Yggdrasil XDG_SESSION_TYPE=wayland
    export LIBGL_ALWAYS_SOFTWARE=1 NO_AT_BRIDGE=1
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
    # the idle pointer is never in the picture: screenshots without `pointer` leave it out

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

    shot() {
        local name=$1 m=$2 kind=$3
        shift 3
        local what=${1:-}
        [ "$m" = "$machine" ] && [[ $name =~ ${ONLY:-.} ]] || return 0
        echo "screenshots: $name"
        # the style: set before the app starts (the panel follows the file too), back to dark after the picture
        local style=dark
        [[ $name == *-light ]] && style=light
        sed -i "s/^style = .*/style = $style/" "$HOME/.config/yggdrasil/appearance.conf"
        [ $style = dark ] || pause 2
        local app=''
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
            env "${env[@]}" "$target/debug/yggdrasil-settings" "$1" > "$work/$name.log" 2>&1 &
            app=$! ;;
        app)
            local prog=$1
            shift
            if [ -n "${APP:-}" ]; then prog=$APP/target/debug/$prog; else prog=$target/debug/$prog; fi
            if declare -F before_app > /dev/null; then before_app; fi
            local lib=()
            [ "${prog##*/}" != yggdrasil-taskmanager ] || lib=(LD_LIBRARY_PATH="$work/lib")
            env "${lib[@]}" "$prog" "$@" > "$work/$name.log" 2>&1 &
            app=$! ;;
        agora)
            # a sandbox in the sandbox: only this window has the made-up system's integration file and pacman
            bwrap --dev-bind / / --ro-bind "$data/agora/integrations" /usr/share/yggdrasil/integrations \
                --setenv PATH "$data/agora/bin:$PATH" --setenv AGORA_PAGE "$1" --die-with-parent \
                "$target/debug/agora" > "$work/$name.log" 2>&1 &
            app=$! ;;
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
                start_panel bwrap --dev-bind / / --ro-bind "$data/older/integrations" /usr/share/yggdrasil/integrations \
                    --setenv YGGDRASIL_OLDER_ROOT "$data/older" --die-with-parent ;;
            fylgja)
                # the Notifications section lists the desktop picture's notifications (sent here when that picture was not made)
                if [ "$2" = 3 ] && [ "$notified" = 0 ]; then notifications; pause 10; fi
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
            app=()
            for i in "minos|$HOME/Pictures" "yggdrasil-settings|appearance" "yggdrasil-pictures|$HOME/Pictures/Morning lake.png"; do
                env YGGDRASIL_SETTINGS_FIXTURE="$fixtures/system.json" "$target/debug/${i%%|*}" "${i#*|}" > "$work/$name-$n.log" 2>&1 &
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
            app=$! ;;
        greeter)
            # as on the login screen: no home folder of an account, no greeter.conf of this computer
            printf 'design = %s\n' "$1" > "$work/greeter.conf"
            env GREETER_CONF="$work/greeter.conf" YGGDRASIL_GREETER_USERS="example:Example User" \
                "$target/debug/yggdrasil-greeter" > "$work/$name.log" 2>&1 &
            app=$! ;;
        player)
            "$target/debug/yggdrasil-player" "$data/films/Evening hills.mp4" > "$work/$name.log" 2>&1 &
            app=$! ;;
        words)
            # the words in a picture, with stand-ins for Tesseract and its box
            ln -sf "$data/bin/standin" "$work/bin/tesseract"
            ln -sf "$data/bin/standin" "$work/bin/bwrap"
            "$target/debug/yggdrasil-pictures" "$data/words/Trail sign.jpg" > "$work/$name.log" 2>&1 &
            app=$! ;;
        clipboard)
            "$target/debug/yggdrasil-clipboard" daemon > "$work/$name-daemon.log" 2>&1 &
            local daemon=$!
            pause 2
            for i in "Rain from 4 pm, take an umbrella" "https://artifextech.sh" "cargo build --locked" "Dentist, Tuesday at 3 pm"; do
                /usr/bin/wl-copy -- "$i"
                pause 1
            done
            "$target/debug/yggdrasil-clipboard" > "$work/$name.log" 2>&1 &
            app=$! ;;
        colorpicker | ruler)
            local below tool=()
            if [ "$kind" = ruler ]; then
                tool=(--ruler)
                "$target/debug/yggdrasil-calculator" > "$work/$name-below.log" 2>&1 &
            else
                "$target/debug/yggdrasil-pictures" "$HOME/Pictures/Evening hills.png" > "$work/$name-below.log" 2>&1 &
            fi
            below=$!
            for i in $(seq 300); do [ -n "$(ctl windows)" ] && break; pause 0.1; done
            pause 3
            "$target/debug/yggdrasil-colorpicker" "${tool[@]}" > "$work/$name.log" 2>&1 &
            app=$!
            for i in $(seq 100); do ctl layers | grep -q yggdrasil-colorpicker && break; pause 0.1; done
            ctl layers | grep -q yggdrasil-colorpicker || { echo "screenshots: $name did not open:"; tail -20 "$work/$name.log"; return 1; } ;;
        password)
            # what the agent tells the box for Agora's helper (packages/polkit/src/agent.rs); its input stays open
            mkfifo "$work/$name.in"
            local ask
            exec {ask}<> "$work/$name.in"
            "$target/debug/yggdrasil-polkit" --dialog <&"$ask" > "$work/$name.log" 2>&1 &
            app=$!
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
            app=$! ;;
        esac
        if [ "$kind" = settings ] || [ "$kind" = app ] || [ "$kind" = agora ] || [ "$kind" = term ] ||
            [[ $kind =~ ^(greeter|player|clipboard|password)$ ]]; then
            for i in $(seq 300); do [ -n "$(ctl windows)" ] && break; kill -0 "$app" 2>/dev/null || break; pause 0.1; done
            [ -n "$(ctl windows)" ] || { echo "screenshots: $name opened no window:"; tail -20 "$work/$name.log"; return 1; }
        elif [ "$kind" = lock ]; then
            for i in $(seq 300); do [ "$(ctl lock | head -1)" = locked ] && break; pause 0.1; done
            # it draws once the wallpaper is read and blurred (seconds in a debug build): black until then
            pause 8
        fi
        local action
        IFS=';' read -ra action <<< "${ACTIONS[$name]:-}"
        # the page laid out and its data read before anything is clicked
        [ ${#action[@]} = 0 ] || pause 4
        for i in "${action[@]}"; do
            # shellcheck disable=SC2086 # a command and its words
            set -- $i
            case "${1:-}" in
            '') ;;
            wait) pause "$2" ;;
            window) ctl place "$(ctl clients | head -1 | cut -f1)" "$2" "$3" "$4" "$5" > /dev/null ;;
            draw) shift && draw "$@" ;;
            agents-demo) agents_demo ;;
            # the pointer is put near and moved there by the virtual mouse (a program sees it arrive), then clicked
            tap) ctl pointer $(($2 - 14)) $(($3 - 10)) > /dev/null && ctl pointer-move 14 10 > /dev/null && pause 0.3 && ctl click > /dev/null ;;
            *) ctl "$@" > /dev/null ;;
            esac || { echo "screenshots: $name: \"$i\" failed" >&2; return 1; }
            pause 0.5
        done
        steady "${OUT:?}/$name.png"
        if [ $style != dark ]; then sed -i "s/^style = .*/style = dark/" "$HOME/.config/yggdrasil/appearance.conf"; fi
        # back to the plain desktop for the next one
        case "$kind" in
        lock)
            # killing a lock leaves the screen locked: unlock it as a person would
            ctl type example > /dev/null
            ctl key Return > /dev/null
            wait "$app" 2>/dev/null || true
            rm -f "$HOME/.config/yggdrasil/lock.conf"
            [ "$(ctl lock | head -1)" = unlocked ] || { echo "screenshots: the lock screen did not unlock" >&2; return 1; } ;;
        settings | app | agora | term | greeter | player | clipboard | colorpicker | ruler | password)
            [ "$kind" != clipboard ] || kill "$daemon" 2>/dev/null
            [[ "$kind" != @(colorpicker|ruler) ]] || kill "$below" 2>/dev/null
            kill "$app" 2>/dev/null; wait "$app" 2>/dev/null || true
            for i in $(seq 100); do [ -z "$(ctl windows)" ] && break; pause 0.1; done
            if [[ $name == *-windows* ]]; then
                sed -i '/^layout =/d' "$HOME/.config/yggdrasil/panel.conf"
                for i in $(seq 100); do ctl layers | grep -q yggdrasil-dock && break; pause 0.1; done
                pause 1
            fi ;;
        tiled)
            kill "${app[@]}" 2>/dev/null; wait "${app[@]}" 2>/dev/null || true
            for i in $(seq 100); do [ -z "$(ctl windows)" ] && break; pause 0.1; done
            rm -f "$HOME/.config/yggdrasil/workspaces.conf"
            [ "$what" = macos ] || sed -i '/^layout =/d' "$HOME/.config/yggdrasil/panel.conf"
            for i in $(seq 100); do ctl layers | grep -q yggdrasil-dock && break; pause 0.1; done
            pause 1 ;;
        panel)
            case "$what" in
            start) panel_call ToggleStart ;;
            calendar) panel_call ToggleCalendar ;;
            older)
                stop_panel
                rm -f "$work/run/yggdrasil-older-said"
                start_panel env ;;
            fylgja) ctl key escape > /dev/null ;;
            # back to the macOS-style layout (its menu and start menu go with the taskbar)
            taskbar)
                sed -i '/^layout =/d; /^taskbar_/d; /^notify_dnd/d' "$HOME/.config/yggdrasil/panel.conf"
                for i in $(seq 100); do ctl layers | grep -q yggdrasil-dock && break; pause 0.1; done ;;
            # a card the picture's own steps opened (an add-on's) is closed again, by a click beside it as a person closes one:
            # the next picture's click on the bar would otherwise only close it
            plain) [ -z "${ACTIONS[$name]:-}" ] || { ctl pointer 400 500 > /dev/null && ctl click > /dev/null; } ;;
            esac
            pause 1 ;;
        esac
    }
    shots
}

ctl() { "$target/debug/yggdrasil-compositor" ctl "$@"; }
# a line drawn by hand: the virtual mouse's button held from the first point through the others (the last bit of each way is a
# step of the mouse itself, which a program sees as motion)
draw() {
    ctl pointer "$1" "$2" > /dev/null
    ctl press > /dev/null
    shift 2
    while [ $# -gt 1 ]; do
        ctl pointer $(($1 - 1)) "$2" > /dev/null
        ctl pointer-move 1 0 > /dev/null
        shift 2
    done
    ctl release > /dev/null
}
# sleep without starting a program (a `sleep` would show in Fylgja's top apps and the Task Manager)
pause() { read -rt "$1" <> <(:) || true; }
panel_call() { /usr/bin/busctl --address="$DBUS_SESSION_BUS_ADDRESS" call org.yggdrasil.Panel /Panel org.yggdrasil.Panel "$@" > /dev/null; }

# a few made-up notifications for the desktop picture (their pop-ups go after 8 s; the Notification Center keeps them)
notified=0
notifications() {
    local n
    notified=1
    for n in "Weather|Rain from 4 pm|Take an umbrella: 80 % chance until the evening." "Agora|Updates installed|12 packages were brought up to date." \
        "Calendar|Dentist at 3 pm|In 30 minutes"; do
        IFS='|' read -r app title body <<< "$n"
        /usr/bin/busctl --address="$DBUS_SESSION_BUS_ADDRESS" call org.freedesktop.Notifications /org/freedesktop/Notifications \
            org.freedesktop.Notifications Notify "susssasa{sv}i" "$app" 0 "" "$title" "$body" 0 0 8000 > /dev/null
    done
}

# a few more for the notification centre (once): two apps' groups with more than their newest, as "+N notifications"
centre_notified=0
centre_notifications() {
    [ "$notified" = 1 ] || notifications
    [ "$centre_notified" = 0 ] || return 0
    centre_notified=1
    local n
    for n in "Calendar|Team meeting at 4 pm|In 1 hour, room 2" "Agora|Downloads finished|2 apps were installed." \
        "Calendar|Lunch with the team|Tomorrow at noon" "Agora|Restart to finish|The system was updated."; do
        IFS='|' read -r app title body <<< "$n"
        /usr/bin/busctl --address="$DBUS_SESSION_BUS_ADDRESS" call org.freedesktop.Notifications /org/freedesktop/Notifications \
            org.freedesktop.Notifications Notify "susssasa{sv}i" "$app" 0 "" "$title" "$body" 0 0 8000 > /dev/null
    done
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

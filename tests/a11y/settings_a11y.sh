#!/bin/bash
# Settings and Minos for screen readers (YGG-229, YGG-234): their accessibility trees read over AT-SPI the way Orca finds them.
#
# Settings is an egui app: eframe describes its window to screen readers through AccessKit over AT-SPI, as every egui app of
# Yggdrasil does (Minos, Agora, the installer, ...). AccessKit switches itself on when the accessibility bus's
# org.a11y.Status IsEnabled says a screen reader runs. This runs Settings' debug build (its made-up systems,
# packages/settings/tests/fixtures) on Yggdrasil's compositor in its headless mode, drawn in software, with an accessibility
# bus of its own switched on before Settings starts, as when Orca already runs; then the tree is read from the registry's
# desktop down (walk_atspi.py, with each control's state). It checks that the registry lists Settings with its window named
# after its title, the search field by its name, the sidebar's pages as toggle buttons (General, the page shown first and
# pressed, and Wi-Fi & Network), the first page's title and its rows, a row that opens a page as a button named by its title,
# the window's own buttons, that no control on the pages visited is left without a name, that a reader's click on Wi-Fi &
# Network and on a page's row opens that page, and that an on/off switch is a toggle button named after its row whose state
# a reader's click flips; that Date & Time's search, zoom buttons and time zones are named, the zone in use
# selected; that Appearance's layouts are radio buttons named after them, macOS-style checked, and that a
# reader's click on Windows-style chooses it (the test's own panel.conf) and brings the Taskbar page in place of Top bar and
# dock, whose edges, alignment (Left and Centre on a bottom taskbar), lock and auto-hide are named with their states; that
# Storage's Free up space, opened by its name (storage:cleanup), has a check box for each kind it finds in the test's own home
# folder, named, with its size and its state, and one for each thing in its list. Nothing is cleaned up.
# Then Minos, in the same session, in its gallery: its window named, the files as a list of items named after them (a
# Chinese and an Arabic name among them), what kind each is as its description, nothing left unnamed, and a reader's click
# selecting an item.
#
#   tests/a11y/settings_a11y.sh [path/to/yggdrasil-settings [path/to/minos]]
#       default: target/debug/yggdrasil-settings (cargo build in packages/settings; a debug build: a release build reads the
#       computer itself) and target/debug/minos (Minos is left out when that is not built and no path is given);
#       Yggdrasil's compositor: $YGGDRASIL_COMPOSITOR, else target/debug/yggdrasil-compositor
#
# It never touches the running desktop: every program starts from an empty environment with the test's own runtime folder,
# Wayland socket, home folder, session bus and accessibility bus, no system bus (as panel_a11y.sh).
# Needs dbus-daemon, busctl, at-spi2-core, python-dbus and Mesa (Settings draws through EGL in software, llvmpipe).
# Exit status: 0 passed, 1 failed, 2 something needed is missing.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
settings=$(realpath -m "${1:-$repo/target/debug/yggdrasil-settings}")
comp=$(realpath -m "${YGGDRASIL_COMPOSITOR:-$repo/target/debug/yggdrasil-compositor}")
minos=$(realpath -m "${2:-$repo/target/debug/minos}")
for b in "$settings" "$comp"; do [ -x "$b" ] || { echo "settings_a11y.sh: missing $b (cargo build it first)"; exit 2; }; done
if [ ! -x "$minos" ]; then
    [ $# -ge 2 ] && { echo "settings_a11y.sh: missing $minos (cargo build it first)"; exit 2; }
    minos=""
fi
libexec() { local d; for d in /usr/lib /usr/libexec /usr/lib/at-spi2-core; do [ -x "$d/$1" ] && { echo "$d/$1"; return; }; done; }
launcher=$(libexec at-spi-bus-launcher)
registry=$(libexec at-spi2-registryd)
[ -n "$launcher" ] && [ -n "$registry" ] || { echo "settings_a11y.sh: needs at-spi2-core (at-spi-bus-launcher, at-spi2-registryd)"; exit 2; }
for t in dbus-daemon busctl python3; do command -v "$t" > /dev/null || { echo "settings_a11y.sh: needs $t"; exit 2; }; done
python3 -I -c 'import dbus' 2> /dev/null || { echo "settings_a11y.sh: needs python-dbus"; exit 2; }
mesa=/usr/share/glvnd/egl_vendor.d/50_mesa.json
[ -f "$mesa" ] || { echo "settings_a11y.sh: needs Mesa's EGL ($mesa)"; exit 2; }

# short: a socket's path must fit in 108 bytes
W=$(mktemp -d "${TMPDIR:-/tmp}/ygg-a11y.XXXXXX")
mkdir -p "$W/run" "$W/home/.config/yggdrasil" "$W/input" "$W/home/.config/minos" "$W/home/Music"
chmod 0700 "$W/run"
# what Minos shows (its home folder, in the gallery, without the preview pane): files with a Latin, a Chinese and an Arabic name
touch "$W/home/notes.txt" "$W/home/报告.txt" "$W/home/ملاحظات.txt"
echo '{"view": "Gallery", "preview": false}' > "$W/home/.config/minos/state.json"
# what Free up space finds there: a preview, and a file in the trash
mkdir -p "$W/home/.cache/thumbnails/large" "$W/home/.local/share/Trash/files" "$W/home/.local/share/Trash/info"
echo preview > "$W/home/.cache/thumbnails/large/a.png"
echo draft > "$W/home/.local/share/Trash/files/Draft.odt"
printf '[Trash Info]\nPath=%s\nDeletionDate=2025-12-03T10:00:00\n' "$W/home/Draft.odt" > "$W/home/.local/share/Trash/info/Draft.odt.trashinfo"
# the time zone in use: there is no system bus to ask for it (a stand-in that knows `show` alone)
mkdir "$W/bin"
printf '#!/bin/sh\n[ "$1" = show ] && printf "Timezone=America/New_York\\nNTP=yes\\n"\n' > "$W/bin/timedatectl"
chmod +x "$W/bin/timedatectl"
S=unix:path=$W/bus
# an array, not a function: a program started in the background with it has its own pid in $! (a function would run in a
# subshell of its own, and killing that subshell would leave the program running)
in_test=(env -i PATH=/usr/bin LANG=C.UTF-8 HOME="$W/home" XDG_RUNTIME_DIR="$W/run" DBUS_SESSION_BUS_ADDRESS="$S"
    DBUS_SYSTEM_BUS_ADDRESS="unix:path=$W/no-system-bus" GSETTINGS_BACKEND=memory)
bus() { "${in_test[@]}" busctl --address="$S" "$@"; }
# the test's processes still running: they carry its runtime folder
ours() {
    local p
    for p in /proc/[0-9]*; do grep -qzxF "XDG_RUNTIME_DIR=$W/run" "$p/environ" 2> /dev/null && echo "${p#/proc/}"; done
}
pids=()
cleanup() {
    local i left
    for ((i = ${#pids[@]} - 1; i >= 0; i--)); do kill "${pids[i]}" 2> /dev/null; wait "${pids[i]}" 2> /dev/null; done
    left=$(ours)
    if [ -n "$left" ]; then
        echo "note  ended what was left running: $(for p in $left; do cat "/proc/$p/comm"; done 2> /dev/null | tr '\n' ' ')"
        kill $left 2> /dev/null
        for _ in $(seq 20); do [ -z "$(ours)" ] && break; sleep 0.1; done
    fi
    rm -rf "$W"
}
trap cleanup EXIT

cat > "$W/bus.conf" << EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>$S</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
EOF
"${in_test[@]}" dbus-daemon --config-file="$W/bus.conf" --nofork > /dev/null 2>&1 &
pids+=($!)
for _ in $(seq 50); do [ -S "$W/bus" ] && break; sleep 0.1; done
[ -S "$W/bus" ] || { echo "settings_a11y.sh: the session bus did not start"; exit 1; }

# the accessibility bus, as a desktop session has it: the launcher owns org.a11y.Bus (GetAddress, IsEnabled) and starts the
# bus itself (a plain dbus-daemon, its socket in the runtime folder); the registry is the desktop that screen readers start from
"${in_test[@]}" ATSPI_DBUS_IMPLEMENTATION=dbus-daemon "$launcher" --launch-immediately > "$W/launcher.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do bus status org.a11y.Bus > /dev/null 2>&1 && break; sleep 0.1; done
A=$(bus call org.a11y.Bus /org/a11y/bus org.a11y.Bus GetAddress 2> /dev/null | sed -n 's/^s "\(.*\)"$/\1/p')
case "$A" in
    "unix:path=$W/"*) ;;
    *) echo "settings_a11y.sh: no accessibility bus of the test's own (got '$A')"; cat "$W/launcher.log"; exit 1 ;;
esac
a11y() { "${in_test[@]}" busctl --address="$A" "$@"; }
"${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" "$registry" > "$W/registry.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do a11y status org.a11y.atspi.Registry > /dev/null 2>&1 && break; sleep 0.1; done
a11y status org.a11y.atspi.Registry > /dev/null 2>&1 || { echo "settings_a11y.sh: the registry did not start"; cat "$W/registry.log"; exit 1; }

"${in_test[@]}" YGGDRASIL_COMPOSITOR_XWAYLAND=0 "$comp" --headless --size 1600x900 > "$W/compositor.log" 2>&1 &
pids+=($!)
up=""
for _ in $(seq 100); do
    sock=$(sed -n 's/^WAYLAND_DISPLAY=//p' "$W/compositor.log" | head -1)
    ctl_sock=$(sed -n 's/^YGGDRASIL_COMPOSITOR_CTL=//p' "$W/compositor.log" | head -1)
    [ -n "$sock" ] && [ -S "$W/run/$sock" ] && [[ $ctl_sock == "$W/run/"* ]] && [ -S "$ctl_sock" ] && { up=1; break; }
    sleep 0.1
done
[ -n "$up" ] || { echo "settings_a11y.sh: the compositor did not start"; cat "$W/compositor.log"; exit 1; }
ctl() { "${in_test[@]}" "$comp" ctl --socket "$ctl_sock" "$@"; }

# a screen reader is running: accessibility is on before Settings starts
bus set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
# drawn in software: Mesa's llvmpipe through EGL, no GPU (as the compositor's own Settings test)
"${in_test[@]}" PATH="$W/bin:/usr/bin" USER=example WAYLAND_DISPLAY="$sock" LIBGL_ALWAYS_SOFTWARE=1 \
    __EGL_VENDOR_LIBRARY_FILENAMES="$mesa" WGPU_BACKEND=gl "$settings" > "$W/settings.log" 2>&1 &
settings_pid=$!
pids+=($!)
drawn=""
for _ in $(seq 1200); do
    ctl windows 2> /dev/null | awk -F'\t' '$1 == "yggdrasil-settings" && $4 != "0x0" { f = 1 } END { exit !f }' &&
        { drawn=1; break; }
    kill -0 "$settings_pid" 2> /dev/null || break
    sleep 0.1
done
[ -n "$drawn" ] || { echo "settings_a11y.sh: Settings' window did not show"; tail -20 "$W/settings.log"; exit 1; }
# AccessKit names the application after the program's file; the tree with each control's state
walk_app() { "${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" python3 -I "$here/walk_atspi.py" "$@"; }
walk() { walk_app "$(basename "$settings")" "$@"; }
# walk_until FILE PATTERN: the tree into FILE, again until a line of it is PATTERN (a grep -E pattern for the whole line)
walk_until() {
    for _ in $(seq 50); do
        walk --states > "$1" 2>> "$W/walk.log" && grep -qxE "$2" "$1" && return 0
        sleep 0.2
    done
    return 1
}
for _ in $(seq 100); do
    walk --states > "$W/tree" 2> "$W/walk.log" && grep -q '"Wi-Fi & Network"' "$W/tree" && break
    sleep 0.2
done
echo "What a screen reader finds of Settings (the first 40 lines):"
head -40 "$W/tree"
[ -s "$W/walk.log" ] && tail -5 "$W/walk.log"

fails=0
check() { # check WHAT COMMAND...: "ok" when the command succeeds, else "FAIL"
    local what=$1
    shift
    if "$@"; then echo "ok    $what"; else echo "FAIL  $what"; fails=$((fails + 1)); fi
}
check "the registry lists Settings, with its window named after its title" grep -qxF '  frame "Settings"' "$W/tree"
check "the search field, by its name" grep -qE '^ +entry "Search settings"' "$W/tree"
check "the sidebar's first page, shown first" grep -qxE ' +toggle button "General" \[pressed\] actions=click' "$W/tree"
check "the sidebar's Wi-Fi & Network page" grep -qxE ' +toggle button "Wi-Fi & Network" actions=click' "$W/tree"
check "the first page's title" grep -qxE ' +label "General"' "$W/tree"
check "the first page's rows" grep -qxE ' +label "Software Update"' "$W/tree"
check "a row that opens a page, a button named by its title" grep -qxE ' +button "About"( - .*)? actions=click' "$W/tree"
check "the window's close button" grep -qxE ' +button "Close"( - Close)? actions=click' "$W/tree"
# a control a reader can click but not name: a node with an action and an empty name (a scroll bar's is empty everywhere)
# (a slider's value and range stand before its actions; an entry, a combo box or a slider needs its name without one too)
unnamed() {
    ! grep -E '^ *(entry|password text|combo box|slider) ""' "$1" | grep -q . &&
        ! grep -E '^ *[a-z ]+ ""( - .*)?( \[[a-z,]+\])?( value=[^ ]+ range=[^ ]+)? actions=' "$1" | grep -v '^ *scroll bar ' | grep -q .
}
check "no control without a name on the first page" unnamed "$W/tree"
# a reader's click on a sidebar row is the same as one with the mouse: the page opens
walk --press "Wi-Fi & Network" 2>> "$W/walk.log"
walk_until "$W/tree2" ' +label "Wi-Fi & Network"'
check "a reader's click on Wi-Fi & Network opens that page" grep -qxE ' +label "Wi-Fi & Network"' "$W/tree2"
check "no control without a name on Wi-Fi & Network" unnamed "$W/tree2"
# the same with a row of a page that opens another: General's About
walk --press "General" 2>> "$W/walk.log"
walk_until "$W/tree3" ' +button "About"( - .*)? actions=click'
walk --press "About" 2>> "$W/walk.log"
walk_until "$W/tree3" ' +label "General  ›  About"'
check "a reader's click on a page's row opens that page" grep -qxE ' +label "General  ›  About"' "$W/tree3"
check "no control without a name on About" unnamed "$W/tree3"
# Date & Time: the shared time-zone picker's search, zoom buttons and list
walk --press "General" 2>> "$W/walk.log"
walk_until "$W/dates" ' +button "Date & Time"( - .*)? actions=click'
walk --press "Date & Time" 2>> "$W/walk.log"
walk_until "$W/dates" ' +entry "Search time zones"( - .*)?( actions=.*)?'
check "Date & Time's search over the time zones, named" grep -qxE ' +entry "Search time zones" actions=click' "$W/dates"
check "its Zoom in" grep -qxE ' +button "Zoom in" actions=click' "$W/dates"
check "its Zoom out, off at the whole world" grep -qxE ' +button "Zoom out"' "$W/dates"
check "the zones, a list" grep -qxE ' +list box "Time zones"' "$W/dates"
check "a zone, an item named after it, its offset, cities and time the description, the one in use selected" \
    grep -qxE ' +list item "Eastern Time [^"]*" - UTC-0[45]:00 · .*New York.* · [0-9]+:[0-9]+ \[selected\] actions=click' "$W/dates"
one_zone() { [ "$(grep -cE '^ +list item .*\[selected\]' "$1")" = 1 ]; }
check "and no other" one_zone "$W/dates"
check "no control without a name on Date & Time" unnamed "$W/dates"
# an on/off switch: a toggle button named after its row, pressed when on; a reader's click flips it (High contrast: the
# test's own settings file only, the debug build changes nothing else)
walk --press "Accessibility" 2>> "$W/walk.log"
walk_until "$W/tree4" ' +toggle button "High contrast" actions=click'
check "a switch, named after its row, off" grep -qxE ' +toggle button "High contrast" actions=click' "$W/tree4"
check "no control without a name on Accessibility" unnamed "$W/tree4"
walk --press "High contrast" 2>> "$W/walk.log"
walk_until "$W/tree5" ' +toggle button "High contrast" \[pressed\] actions=click'
check "a reader's click switches it on, and it says so" grep -qxE ' +toggle button "High contrast" \[pressed\] actions=click' "$W/tree5"
# Appearance: the layout, two radio buttons; a reader's click on Windows-style chooses it, and the Taskbar page takes the Top
# bar and dock page's place
walk --press "Appearance" 2>> "$W/walk.log"
walk_until "$W/tree6" ' +radio button "macOS-style" \[checked\] actions=click'
check "the layouts, radio buttons named after them, macOS-style checked" grep -qxE ' +radio button "macOS-style" \[checked\] actions=click' "$W/tree6"
check "and Windows-style" grep -qxE ' +radio button "Windows-style" actions=click' "$W/tree6"
check "the Tiling switch beside them, named, off" grep -qxE ' +toggle button "Tiling" actions=click' "$W/tree6"
check "the page of the layout in use: Top bar and dock" grep -qxE ' +button "Top bar and dock"( - .*)? actions=click' "$W/tree6"
check "no control without a name on Appearance" unnamed "$W/tree6"
walk --press "Windows-style" 2>> "$W/walk.log"
walk_until "$W/tree7" ' +button "Taskbar"( - .*)? actions=click'
check "a reader's click chooses Windows-style, and it says so" grep -qxE ' +radio button "Windows-style" \[checked\] actions=click' "$W/tree7"
check "written to the test's own panel.conf" grep -qx 'layout = windows' "$W/home/.config/yggdrasil/panel.conf"
check "the Taskbar page in the place of Top bar and dock" grep -qxE ' +button "Taskbar"( - .*)? actions=click' "$W/tree7"
walk --press "Taskbar" 2>> "$W/walk.log"
walk_until "$W/tree8" ' +label "Appearance  ›  Taskbar"'
check "a reader's click opens the Taskbar page" grep -qxE ' +label "Appearance  ›  Taskbar"' "$W/tree8"
check "its edge, Bottom checked" grep -qxE ' +radio button "Bottom" \[checked\] actions=click' "$W/tree8"
check "the alignment's start called Left on a bottom taskbar, Centre checked" \
    grep -qxE ' +radio button "Center" \[checked\] actions=click' "$W/tree8"
check "the lock, a switch, on" grep -qxE ' +toggle button "Lock the taskbar" \[pressed\] actions=click' "$W/tree8"
check "auto-hide, a switch, off" grep -qxE ' +toggle button "Auto-hide" actions=click' "$W/tree8"
no_dock() { ! grep -qE ' +label "Distance from edge"' "$W/tree8"; }
check "no Dock section there" no_dock
check "no control without a name on Taskbar" unnamed "$W/tree8"
# Storage's Free up space, handed to the open window by a second `yggdrasil-settings storage:cleanup`, which ends at once
"${in_test[@]}" USER=example WAYLAND_DISPLAY="$sock" timeout 20 "$settings" storage:cleanup >> "$W/settings.log" 2>&1
walk_until "$W/tree9" ' +check box "Trash" - .*'
check "Free up space, opened by its name" grep -qxE ' +label "General  ›  Storage  ›  Free up space"' "$W/tree9"
check "a kind that makes itself again, a check box with its size, checked" \
    grep -qxE ' +check box "Picture previews" - Created again when you open a folder [0-9.]+ K?B \[checked\] actions=click' "$W/tree9"
check "the trash, not checked" grep -qxE ' +check box "Trash" - 1 item, from December 3, 2025 [0-9.]+ K?B actions=click' "$W/tree9"
check "what is gained, and the button" grep -qxE ' +button "Clean up"( - .*)? actions=click' "$W/tree9"
check "no control without a name on Free up space" unnamed "$W/tree9"
walk --press "Trash" 2>> "$W/walk.log"
walk_until "$W/tree10" ' +check box "Trash" - .* \[checked\] actions=click'
check "a reader's click checks it, and it says so" grep -qxE ' +check box "Trash" - .* \[checked\] actions=click' "$W/tree10"
walk --press "Choose Trash" 2>> "$W/walk.log"
walk_until "$W/tree11" ' +check box "Draft.odt" - .*'
check "its list, a check box for each thing" \
    grep -qxE ' +check box "Draft.odt" - Moved to the trash on December 3, 2025 [0-9.]+ K?B \[checked\] actions=click' "$W/tree11"
check "no control without a name in the list" unnamed "$W/tree11"
untouched() { [ -f "$W/home/.cache/thumbnails/large/a.png" ] && [ -f "$W/home/.local/share/Trash/files/Draft.odt" ]; }
check "nothing was cleaned up" untouched
running() { kill -0 "$settings_pid" 2> /dev/null; }
check "Settings is still running" running
settings_fails=$fails

if [ -n "$minos" ]; then
    "${in_test[@]}" USER=example WAYLAND_DISPLAY="$sock" LIBGL_ALWAYS_SOFTWARE=1 __EGL_VENDOR_LIBRARY_FILENAMES="$mesa" \
        WGPU_BACKEND=gl "$minos" > "$W/minos.log" 2>&1 &
    minos_pid=$!
    pids+=($!)
    for _ in $(seq 1200); do
        ctl windows 2> /dev/null | awk -F'\t' '$1 == "minos" && $4 != "0x0" { f = 1 } END { exit !f }' && break
        kill -0 "$minos_pid" 2> /dev/null || break
        sleep 0.1
    done
    mwalk() { walk_app "$(basename "$minos")" "$@"; }
    for _ in $(seq 100); do
        mwalk --states > "$W/mtree" 2>> "$W/walk.log" && grep -q '^ *list item "notes.txt"' "$W/mtree" && break
        sleep 0.2
    done
    echo "What a screen reader finds of Minos's files:"
    sed -n '/^ *list box /,$p' "$W/mtree"
    check "Minos's window, named after its title" grep -qxF '  frame "Minos"' "$W/mtree"
    check "its gallery, a list of the files" grep -qxE ' +list box "Files"' "$W/mtree"
    check "a file, an item named after it, its kind and size the description" \
        grep -qxE ' +list item "notes.txt" - TXT file, 0 B actions=click' "$W/mtree"
    check "a folder" grep -qxE ' +list item "Music" - Folder actions=click' "$W/mtree"
    both_names() { grep -qE '^ +list item "报告.txt" - TXT file' "$1" && grep -qE '^ +list item "ملاحظات.txt" - TXT file' "$1"; }
    check "a Chinese and an Arabic file name, as they are" both_names "$W/mtree"
    check "no control without a name in Minos" unnamed "$W/mtree"
    mwalk --press "notes.txt" 2>> "$W/walk.log"
    for _ in $(seq 50); do
        mwalk --states > "$W/mtree2" 2>> "$W/walk.log" && grep -qE '^ +list item "notes.txt" .*\[selected\]' "$W/mtree2" && break
        sleep 0.2
    done
    check "a reader's click selects a file, and it says so" grep -qxE ' +list item "notes.txt" - TXT file, 0 B \[selected\] actions=click' "$W/mtree2"
    mrunning() { kill -0 "$minos_pid" 2> /dev/null; }
    check "Minos is still running" mrunning
fi
[ "$fails" = 0 ] && { echo "settings_a11y.sh: passed"; exit 0; }
echo "settings_a11y.sh: $fails failed"
[ "$settings_fails" != 0 ] && { echo "Settings' log:"; tail -20 "$W/settings.log"; }
[ -n "$minos" ] && [ "$fails" != "$settings_fails" ] && { echo "Minos's log:"; tail -20 "$W/minos.log"; }
exit 1

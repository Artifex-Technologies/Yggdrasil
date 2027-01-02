#!/bin/bash
# The panel for screen readers: its accessibility tree read over AT-SPI the way Orca finds it, and a button pressed through it.
#
# The panel describes its bar, dock, notification pop-ups and kept notifications to screen readers (packages/panel/src/a11y.rs,
# AccessKit over AT-SPI). This runs it on Yggdrasil's compositor in its headless mode with an accessibility bus of its own
# (at-spi2-core's bus launcher and registry), switches accessibility on as a screen reader does, sends it a notification and
# reads the tree from the registry's desktop down (walk_atspi.py). It checks that the bar has the start button, the first
# desktop, the clock (which opens the calendar), the notifications button and the test's own add-on; the dock its pinned app and
# the trash; the pop-up and the kept list the notification; every button the "click" action; that the countdown before a
# restart is told with the time left and how to stop it (YGG-652); that a reader's click on the
# start button opens the start menu, whose search, pins, apps and power choices are there by role and name in both of its styles, the
# reader's focus going where the keys go (YGG-619); that the reader's focus follows the arrow keys along Fylgja's section titles; that
# Fylgja's Wallpaper section lists its pictures, the one in use as "current"; that a question which waits for an answer has its
# buttons in the kept list, where a reader's click answers it at once, and the keyboard once it was there to be read
# (YGGDRASIL_PANEL_SEEN_MS makes that three seconds here; a debug build alone reads it), for as long as its program waits; that a
# text longer than its row is read whole, and has a caret in the open list that a reader's click and the keyboard press; that the
# arrow of a bar with more on it than it has room for says how many things are behind it and whether its list is open, that the
# list has them by name, a reader's click on one is a click on its pill and the reader follows the keys along them, and that the sign
# of a shared screen is on that bar; and, in the Windows-style layout, that quick settings (opened by the call Super+A makes) is a
# dialog whose tiles, arrows and sliders say what they are and their state, with the made-up Wi-Fi, Bluetooth and sound of
# tests/screenshots/panel-fixture.json (YGGDRASIL_PANEL_FIXTURE, which only a debug build reads), and that a reader's click on the
# Wi-Fi arrow opens the Wi-Fi page with its networks.
#
#   tests/a11y/panel_a11y.sh [path/to/yggdrasil-panel]
#       default panel: target/debug/yggdrasil-panel; Yggdrasil's compositor: $YGGDRASIL_COMPOSITOR, else
#       target/debug/yggdrasil-compositor (cargo build in packages/panel and packages/compositor first)
#
# It never touches the running desktop: every program starts from an empty environment with the test's own runtime folder,
# Wayland socket, home folder, session bus (no service activation) and accessibility bus, no system bus, GSettings in memory
# (never dconf), an empty folder in place of /dev/input (YGGDRASIL_PANEL_INPUT: the panel never reads the computer's mice) and of
# /proc (YGGDRASIL_PANEL_PROC: a full drive of the computer's brings no pop-up), and a folder of integration files of the test's
# own (YGGDRASIL_PANEL_ADDONS: the computer's bar add-ons are never run, nor reach the network, and a warning of its security
# monitor brings no pop-up).
# Whatever is left running at the end is found by its runtime folder and ended.
# Needs dbus-daemon, busctl, notify-send (libnotify), at-spi2-core and python-dbus.
# Exit status: 0 passed, 1 failed, 2 something needed is missing.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
panel=$(realpath -m "${1:-$repo/target/debug/yggdrasil-panel}")
comp=$(realpath -m "${YGGDRASIL_COMPOSITOR:-$repo/target/debug/yggdrasil-compositor}")
for b in "$panel" "$comp"; do [ -x "$b" ] || { echo "panel_a11y.sh: missing $b (cargo build it first)"; exit 2; }; done
libexec() { local d; for d in /usr/lib /usr/libexec /usr/lib/at-spi2-core; do [ -x "$d/$1" ] && { echo "$d/$1"; return; }; done; }
launcher=$(libexec at-spi-bus-launcher)
registry=$(libexec at-spi2-registryd)
[ -n "$launcher" ] && [ -n "$registry" ] || { echo "panel_a11y.sh: needs at-spi2-core (at-spi-bus-launcher, at-spi2-registryd)"; exit 2; }
for t in dbus-daemon busctl notify-send python3; do command -v "$t" > /dev/null || { echo "panel_a11y.sh: needs $t"; exit 2; }; done
python3 -I -c 'import dbus' 2> /dev/null || { echo "panel_a11y.sh: needs python-dbus"; exit 2; }

# short: a socket's path must fit in 108 bytes
W=$(mktemp -d "${TMPDIR:-/tmp}/ygg-a11y.XXXXXX")
mkdir -p "$W/run" "$W/home/.config/yggdrasil" "$W/home/.local/share/applications" "$W/input" "$W/proc" "$W/addons" "$W/bin"
# nothing here ends a session or the computer: the program the panel asks for it only notes that it was asked
printf '#!/bin/sh\necho "$@" >> "%s"\n' "$W/logout-asked" > "$W/bin/yggdrasil-logout"
chmod +x "$W/bin/yggdrasil-logout"
chmod 0700 "$W/run"
S=unix:path=$W/bus
# an array, not a function: a program started in the background with it has its own pid in $! (a function would run in a
# subshell of its own, and killing that subshell would leave the program running)
in_test=(env -i PATH="$W/bin:/usr/bin" LANG=C.UTF-8 HOME="$W/home" XDG_RUNTIME_DIR="$W/run" DBUS_SESSION_BUS_ADDRESS="$S"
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
[ -S "$W/bus" ] || { echo "panel_a11y.sh: the session bus did not start"; exit 1; }

# the accessibility bus, as a desktop session has it: the launcher owns org.a11y.Bus (GetAddress, IsEnabled) and starts the
# bus itself (a plain dbus-daemon, its socket in the runtime folder); the registry is the desktop that screen readers start from
"${in_test[@]}" ATSPI_DBUS_IMPLEMENTATION=dbus-daemon "$launcher" --launch-immediately > "$W/launcher.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do bus status org.a11y.Bus > /dev/null 2>&1 && break; sleep 0.1; done
A=$(bus call org.a11y.Bus /org/a11y/bus org.a11y.Bus GetAddress 2> /dev/null | sed -n 's/^s "\(.*\)"$/\1/p')
case "$A" in
    "unix:path=$W/"*) ;;
    *) echo "panel_a11y.sh: no accessibility bus of the test's own (got '$A')"; cat "$W/launcher.log"; exit 1 ;;
esac
a11y() { "${in_test[@]}" busctl --address="$A" "$@"; }
"${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" "$registry" > "$W/registry.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do a11y status org.a11y.atspi.Registry > /dev/null 2>&1 && break; sleep 0.1; done
a11y status org.a11y.atspi.Registry > /dev/null 2>&1 || { echo "panel_a11y.sh: the registry did not start"; cat "$W/registry.log"; exit 1; }

"${in_test[@]}" YGGDRASIL_COMPOSITOR_XWAYLAND=0 "$comp" --headless --size 1920x1080 > "$W/compositor.log" 2>&1 &
pids+=($!)
up=""
for _ in $(seq 100); do
    sock=$(sed -n 's/^WAYLAND_DISPLAY=//p' "$W/compositor.log" | head -1)
    ctl_sock=$(sed -n 's/^YGGDRASIL_COMPOSITOR_CTL=//p' "$W/compositor.log" | head -1)
    [ -n "$sock" ] && [ -S "$W/run/$sock" ] && [[ $ctl_sock == "$W/run/"* ]] && [ -S "$ctl_sock" ] && { up=1; break; }
    sleep 0.1
done
[ -n "$up" ] || { echo "panel_a11y.sh: the compositor did not start"; cat "$W/compositor.log"; exit 1; }
ctl() { "${in_test[@]}" "$comp" ctl --socket "$ctl_sock" "$@"; }

# the dock: one app pinned, the test's own
printf 'ygg-a11y-test\n' > "$W/home/.config/yggdrasil/dock"
printf '[Desktop Entry]\nType=Application\nName=Test App\nExec=touch %s\n' "$W/started" > "$W/home/.local/share/applications/ygg-a11y-test.desktop"
# the notch's wallpapers: a folder of the test's own (its pictures need not load: a reader hears their names), one in use, which
# has a title
mkdir -p "$W/home/Walls"
: > "$W/home/Walls/a-test.png"
: > "$W/home/Walls/b-test.png"
printf 'title = The Castle\n' > "$W/home/Walls/b-test.txt"
printf 'folder = %s\n' "$W/home/Walls" > "$W/home/.config/yggdrasil/wallpapers.conf"
printf '%s\n' "$W/home/Walls/b-test.png" > "$W/home/.config/yggdrasil/wallpaper"
# the bar: one add-on, the test's own, with a card; what is pressed there is only noted
cat > "$W/card.json" << 'EOF'
{"text": "42", "lines": [{"title": "This week", "value": "3 h", "note": "of 5"}], "help": "The test's own.",
 "card": [{"buttons": [{"id": "go", "label": "Go on"}]}, {"field": {"id": "name", "hint": "Its name", "value": "Tea"}}]}
EOF
printf '#!/bin/sh\necho "$@" >> "%s"\n' "$W/pressed" > "$W/act"
chmod +x "$W/act"
printf 'kind = bar-item\nname = Test add-on\nfile = %s\nact = %s\n' "$W/card.json" "$W/act" > "$W/addons/ygg-a11y-test.conf"
"${in_test[@]}" WAYLAND_DISPLAY="$sock" YGGDRASIL_PANEL_INPUT="$W/input" YGGDRASIL_PANEL_PROC="$W/proc" YGGDRASIL_PANEL_ADDONS="$W/addons" \
    YGGDRASIL_PANEL_FIXTURE="$repo/tests/screenshots/panel-fixture.json" YGGDRASIL_PANEL_SEEN_MS=3000 XDG_CURRENT_DESKTOP=Yggdrasil \
    "$panel" > "$W/panel.log" 2>&1 &
panel_pid=$!
pids+=($!)
up=""
for _ in $(seq 300); do
    ctl layers 2> /dev/null | awk -F'\t' '$2 == "yggdrasil-dock" && $5 != "0x0" { f = 1 } END { exit !f }' &&
        bus status org.freedesktop.Notifications > /dev/null 2>&1 && { up=1; break; }
    sleep 0.1
done
[ -n "$up" ] || { echo "panel_a11y.sh: the panel did not start"; tail -20 "$W/panel.log"; exit 1; }

# a screen reader starting switches accessibility on; the panel then joins the registry and sends its tree
bus set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
# critical, so its pop-up stays 14 s, time enough to read it; no sound
bus call org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications Notify 'susssasa{sv}i' \
    "A11y test" 0 "" "Hello" "A notification for the screen reader" 0 2 urgency y 2 suppress-sound b true 0 > /dev/null
# AccessKit names the application after the program's file
walk() { "${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" python3 -I "$here/walk_atspi.py" "$(basename "$panel")" "$@"; }
for _ in $(seq 100); do
    walk > "$W/tree" 2> "$W/walk.log" && grep -q '^      button "Start menu"' "$W/tree" &&
        grep -q '^      button "Dismiss notification"' "$W/tree" && break
    sleep 0.2
done
echo "What a screen reader finds of the panel:"
cat "$W/tree"
[ -s "$W/walk.log" ] && tail -5 "$W/walk.log"

fails=0
check() { # check WHAT COMMAND...: "ok" when the command succeeds, else "FAIL"
    local what=$1
    shift
    if "$@"; then echo "ok    $what"; else echo "FAIL  $what"; fails=$((fails + 1)); fi
}
# under PART LINE: a node right under one part of the panel's window (PART: the part's line, four spaces in; LINE: an extended
# regular expression for the node's whole line)
under() { awk -v head="    $1" '$0 == head { on = 1; next } /^    [^ ]/ { on = 0 } on' "$W/tree" | grep -qxE -- "      $2"; }
check "the registry lists the panel, with its window" grep -qxF '  frame "Desktop"' "$W/tree"
check "the bar's start button" under 'tool bar "Top bar"' 'button "Start menu" actions=click'
check "the bar's first desktop" under 'tool bar "Top bar"' 'button "Desktop 1" actions=click'
check "the bar's clock, which opens the calendar" under 'tool bar "Top bar"' 'button "Clock, [^"]+" - Opens the calendar actions=click'
check "the bar's notifications button, one unread" under 'tool bar "Top bar"' 'button "Notifications, 1 unread" actions=click'
check "the bar's add-on, the test's own" under 'tool bar "Top bar"' 'button "Test add-on, 42" - Opens its details actions=click'
check "the dock's pinned app" under 'tool bar "Dock"' 'button "Test App" actions=click'
check "the dock's trash" under 'tool bar "Dock"' 'button "Trash" actions=click'
check "the pop-up's notification" under 'log "New notifications"' \
    'list item "A11y test: Hello" - A notification for the screen reader actions=click'
check "the pop-up's dismiss button" under 'log "New notifications"' 'button "Dismiss notification" actions=click'
check "the kept notification" under 'list "Kept notifications"' 'list item "A11y test: Hello" - A notification for the screen reader'
buttons=$(grep -c '^ *button ' "$W/tree")
unclickable=$(grep '^ *button ' "$W/tree" | grep -cv ' actions=click$')
clickable() { [ "$buttons" -gt 0 ] && [ "$unclickable" = 0 ]; }
tree_until() { # tree_until COMMAND...: reads the tree until the command succeeds, 5 s at most
    for _ in $(seq 25); do walk > "$W/tree" 2> /dev/null && "$@" && return; sleep 0.2; done
    return 1
}
focus_until() { # focus_until LINE: waits for the reader's focus to be there, 5 s at most; what has it is in $reader
    for _ in $(seq 50); do
        reader=$(walk --focused 2> /dev/null)
        [ "$reader" = "$1" ] && return
        sleep 0.1
    done
    return 1
}
check "every button can be clicked ($buttons buttons, $unclickable without the action)" clickable

# a reader's click is the same as one with the mouse: the start menu opens and takes the keyboard
walk --press "Start menu"
start_menu=$'layer\tyggdrasil-popup'
for _ in $(seq 50); do
    focus=$(ctl focus | cut -f1,2)
    [ "$focus" = "$start_menu" ] && break
    sleep 0.1
done
check "a reader's click on the start button opens the start menu (the keyboard: ${focus//$'\t'/ })" [ "$focus" = "$start_menu" ]

# what is in it (YGG-619), in both of its styles: the search, the pins, every app and the power choices by role and name, with the
# reader's focus where the keys are; a key or a click opens the test's own app, which notes that it was started
started() { for _ in $(seq 50); do [ -e "$W/started" ] && { rm "$W/started"; return; }; sleep 0.1; done; return 1; }
closed() { for _ in $(seq 50); do ctl layers | grep -q yggdrasil-popup || return 0; sleep 0.1; done; return 1; }
in_menu() { under 'dialog "Start menu"' "$1"; }
row() { awk -v head="      list \"$1\"" '$0 == head { on = 1; next } /^ {0,6}[^ ]/ { on = 0 } on' "$W/tree" | grep -qxF -- "        $2"; }
own='list item "Test App" actions=click'
open_start() { walk --press "Start menu"; tree_until in_menu 'button "Power" - .*'; }
menu_checks() { # menu_checks STYLE PINS
    check "$1: the search has the reader's focus" focus_until 'entry "Search apps"'
    check "$1: a pin" row "$2" "$own"
    ctl key Tab > /dev/null
    check "$1: Tab goes to the pins" focus_until 'list item "Test App"'
    ctl key Return > /dev/null
    check "$1: Enter there opens the app" started
    check "$1: and the menu closes" closed
    open_start
    ctl key shift+Tab > /dev/null
    check "$1: Shift+Tab goes back to the power choices" focus_until 'menu item "Lock"'
    ctl key Down > /dev/null
    check "$1: an arrow goes to the next choice" focus_until 'menu item "Sleep"'
    walk > "$W/tree" 2> /dev/null
    for c in Lock Sleep "Log out" Restart "Shut down"; do
        check "$1: the choice $c" grep -qxF "        menu item \"$c\" actions=click" "$W/tree"
    done
    # typed from there, it goes to the search
    for k in t e s t space a p p; do ctl key "$k" > /dev/null; done
    check "$1: what was typed is found" tree_until row Results "$own"
    check "$1: the search says what Enter opens" tree_until in_menu 'entry "Search apps" - Enter opens Test App.*'
    walk --press "Test App" "Results"
    check "$1: a reader's click opens it" started
    check "$1: and the menu closes too" closed
}
tree_until in_menu 'button "Power" - .*'
echo "What a screen reader finds of the start menu:"
sed -n '/^    dialog "Start menu"/,/^    [^ d]/p' "$W/tree" | head -40
check "Simple: all apps" row "All apps" "$own"
menu_checks Simple Pinned
printf 'start_theme = folders\n' > "$W/home/.config/yggdrasil/panel.conf"
folders() { open_start; row Favorites "$own" && return; ctl key Escape > /dev/null; closed; return 1; }
for _ in $(seq 10); do folders && break; sleep 0.3; done
menu_checks Folders Favorites
open_start
folder=$(awk '$0 == "      list \"Folders\"" { on = 1; next } on && /^        list item/ { split($0, p, "\""); print p[2]; exit }' "$W/tree")
walk --press "$folder"
check "Folders: a reader's click on a folder ($folder) lists its apps" tree_until grep -qxF "      list \"$folder\"" "$W/tree"
rm "$W/home/.config/yggdrasil/panel.conf"

# the reader follows the keyboard in Fylgja (YGG-215): opened on Today by its shortcut, Right puts the focus on Stats' title;
# closed, nothing of the panel has the focus
ctl key Escape > /dev/null
for _ in $(seq 50); do ctl layers | grep -q yggdrasil-popup || break; sleep 0.1; done
bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ShowFylgja u 1 > /dev/null
for _ in $(seq 50); do [ "$(ctl focus | cut -f1,2)" = "$start_menu" ] && break; sleep 0.1; done
ctl key Right > /dev/null
for _ in $(seq 50); do
    reader=$(walk --focused 2> /dev/null)
    [ "$reader" = 'button "Fylgja, Stats"' ] && break
    sleep 0.1
done
check "the reader's focus on the notch's title the arrow moved to (${reader:-nothing})" [ "$reader" = 'button "Fylgja, Stats"' ]
ctl key Escape > /dev/null
for _ in $(seq 50); do
    reader=$(walk --focused 2> /dev/null)
    [ -z "$reader" ] && break
    sleep 0.1
done
check "no focus left in the panel once the notch closed (${reader:-nothing})" [ -z "$reader" ]

# the notch's Wallpaper section (YGG-214): the pictures of the page shown by name, the wallpaper in use saying "current"
bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ShowFylgja u 4 > /dev/null
for _ in $(seq 50); do
    walk > "$W/tree" 2> /dev/null && grep -q 'list "Fylgja, Wallpaper"' "$W/tree" && break
    sleep 0.1
done
check "the wallpaper in use says so" under 'list "Fylgja, Wallpaper"' 'list item "The Castle, current" - Wallpaper actions=click'
check "another wallpaper does not" under 'list "Fylgja, Wallpaper"' 'list item "a-test" - Wallpaper actions=click'
ctl key Escape > /dev/null

# the other cards that hang open (YGG-26): the calendar, an add-on's card, and Fylgja's Controls and Power
calendar() { under 'dialog "Calendar"' "$1"; }
day() { grep -qxE "        list item \"$1\"" "$W/tree"; }
month=$(date +'%B %Y') other=$(date -d "$(date +%Y-%m-15) +1 month" +'%B %Y')
walk --press "Clock, $(sed -n 's/^      button "Clock, \([^"]*\)".*/\1/p' "$W/tree" | head -1)"
check "a reader's click on the clock opens the calendar, a list of this month's days" tree_until calendar "list \"$month\""
check "with today among them" day "$(date +'%A, %B %-d'), today"
walk --press "Next month"
check "a reader's click goes to the next month" tree_until calendar "list \"$other\""
check "where no day is today" [ "$(grep -c ', today"' "$W/tree")" = 0 ]
walk --press "Back to this month"
check "and back" tree_until calendar "list \"$month\""
ctl key Escape > /dev/null
no_calendar() { ! grep -q 'dialog "Calendar"' "$W/tree"; }
check "nothing of it once it is closed" tree_until no_calendar
card() { under 'dialog "Test add-on"' "$1"; }
walk --press "Test add-on, 42"
check "an add-on's card with its values" tree_until card 'label "This week, 3 h, of 5"'
check "its help" card "label \"The test's own.\""
check "its field, with what is in it" card 'entry "Its name" actions=click'
walk --press "Go on"
noted() { grep -qxF "$1" "$W/pressed" 2> /dev/null; }
for _ in $(seq 50); do noted go && break; sleep 0.1; done
check "a reader's click on its button reaches the add-on" noted go
walk --press "Its name"
check "one on its field puts the typing there" focus_until 'entry "Its name"'
ctl key s > /dev/null
for _ in $(seq 50); do noted "name Teas" && break; sleep 0.1; done
check "and what is typed reaches the add-on" noted "name Teas"
ctl key Escape > /dev/null
bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ShowFylgja u 0 > /dev/null
controls() { under 'panel "Fylgja, Controls"' "$1"; }
check "Fylgja's Controls: a tile with its state" tree_until controls 'button "Wi-Fi, on, connected to Example Home" - Turns Wi-Fi off actions=click'
check "the volume" controls 'slider "Volume, 64%"'
walk --press "Night light temperature"
temperature() { grep -qE "^      slider \"Night light temperature, [0-9]+ kelvin\"" "$W/tree"; }
check "a reader's click opens what is behind an arrow" tree_until temperature
echo "What a screen reader finds of Fylgja's Controls:"
sed -n '/^    panel "Fylgja, Controls"/,/^    [^ p]/p' "$W/tree"
ctl key Escape > /dev/null # (the arrow's part first, then Fylgja)
no_temperature() { ! temperature; }
check "Escape closes that part" tree_until no_temperature
ctl key Escape > /dev/null
no_controls() { ! grep -q '"Fylgja, Controls"' "$W/tree"; }
check "and then Fylgja" tree_until no_controls
bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ShowFylgja u 5 > /dev/null
check "Fylgja's Power, with its choices" tree_until under 'panel "Fylgja, Power"' 'button "Restart" actions=click'
ctl key Escape > /dev/null

# questions that wait for an answer, asked as the firewall does (YGG-516): each one's buttons are in the kept list for as long as
# its program waits, a reader's click answers it, and the reader follows the keyboard onto them
ask() { # ask NAME: its program is $asker (it waits a minute at most, as the firewall's does five), the answer goes to $W/NAME
    "${in_test[@]}" timeout 60 notify-send -t 0 -a "A11y test" -h boolean:suppress-sound:true -A yes=Yes -A no=No \
        "$1" "A question for the screen reader" > "$W/$1" 2> /dev/null &
    asker=$!
    pids+=($!)
}
# kept PATTERN: a line under one of the kept notifications, eight spaces in (the pop-ups' buttons are not)
kept() { awk '$0 == "    list \"Kept notifications\"" { on = 1; next } /^    [^ ]/ { on = 0 } on' "$W/tree" | grep -qxF -- "        $1"; }
gone() { ! kept "$1"; }
ask first
first=$asker
check "a waiting question's button in the kept list" tree_until kept 'button "Yes" - A11y test: first actions=click'
check "and its other one" kept 'button "No" - A11y test: first actions=click'
# in the kept list, not on the pop-up; a reader's click names its button, so it does not have to wait like any other press
walk --press "Yes" "Kept notifications"
wait "$first"
check "a reader's click there answers it at once ($(cat "$W/first"))" [ "$(cat "$W/first")" = yes ]
check "its buttons are gone" tree_until gone 'button "Yes" - A11y test: first actions=click'
ask second
second=$asker
tree_until kept 'button "No" - A11y test: second actions=click'
bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ShowFylgja u 3 > /dev/null
for _ in $(seq 50); do [ "$(ctl focus | cut -f1,2)" = "$start_menu" ] && break; sleep 0.1; done
ctl key Down > /dev/null
ctl key Right > /dev/null
for _ in $(seq 50); do
    reader=$(walk --focused 2> /dev/null)
    [ "$reader" = 'button "No"' ] && break
    sleep 0.1
done
check "the reader's focus on the button the keyboard is on (${reader:-nothing})" [ "$reader" = 'button "No"' ]
sleep 4
ctl key Return > /dev/null
wait "$second"
check "Enter answers it ($(cat "$W/second"))" [ "$(cat "$W/second")" = no ]
ctl key Escape > /dev/null
ask third
tree_until kept 'button "Yes" - A11y test: third actions=click'
kill "$asker"
check "no buttons once the program that asked is gone" tree_until gone 'button "Yes" - A11y test: third actions=click'
check "and the notification still there" grep -q '^      list item "A11y test: third"' "$W/tree"

# a text longer than its row in the list (YGG-550): a reader has all of it in any case; in the open list its caret says whether the
# row shows it all, and the reader follows the keyboard onto it
long="The update was cut short, and this computer may not start again before it is repaired: do not switch it off until then"
bus call org.freedesktop.Notifications /org/freedesktop/Notifications org.freedesktop.Notifications Notify 'susssasa{sv}i' \
    "Long test" 0 "" "Warning" "$long" 0 2 urgency y 0 suppress-sound b true 0 > /dev/null
caret() { kept "button \"Full text, $1\" - Long test: Warning actions=click"; }
no_caret() { ! caret hidden && ! caret shown; }
whole_text() { grep -qxF "      list item \"Long test: Warning\" - $long" "$W/tree"; }
check "the whole of a long text" tree_until whole_text
check "no caret while no list is open" no_caret
bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ShowFylgja u 3 > /dev/null
check "its caret in the open list" tree_until caret hidden
walk --press "Full text, hidden" "Kept notifications"
check "a reader's click there opens its row out" tree_until caret shown
for _ in $(seq 50); do [ "$(ctl focus | cut -f1,2)" = "$start_menu" ] && break; sleep 0.1; done
ctl key Down > /dev/null
for _ in $(seq 50); do
    reader=$(walk --focused 2> /dev/null)
    [ "$reader" = 'button "Full text, shown"' ] && break
    sleep 0.1
done
check "the reader's focus on the caret the keyboard is on (${reader:-nothing})" [ "$reader" = 'button "Full text, shown"' ]
ctl key Return > /dev/null
check "Enter closes the row" tree_until caret hidden
check "with the whole text still there for the reader" whole_text
ctl key Escape > /dev/null
check "no caret once the list is closed" tree_until no_caret

# more on the bar than it has room for (YGG-585): on a small screen two add-ons with texts too long for it and one that wants
# attention, which go behind the arrow with the one from the start, and the sign of a shared screen, which a line in bar-hidden does
# not take away
ctl resize HEADLESS-1 1024x768 > /dev/null
printf 'screen-sharing\n' > "$W/home/.config/yggdrasil/bar-hidden"
printf '{"text": "Sharing", "state": "alert"}\n' > "$W/sharing.json"
printf 'kind = bar-item\nname = Screen sharing\nfile = %s\n' "$W/sharing.json" > "$W/addons/screen-sharing.conf"
printf '#!/bin/sh\n: > "%s"\n' "$W/opened" > "$W/open"
chmod +x "$W/open"
printf '{"text": "Almost full", "state": "warn"}\n' > "$W/first.json"
printf 'kind = bar-item\nname = First\nfile = %s\nopen = %s\n' "$W/first.json" "$W/open" > "$W/addons/crowd-1.conf"
for n in 2 3; do printf 'kind = bar-item\nname = Number %s\ntext = %s\n' "$n" "as much text as an add-on may have here" > "$W/addons/crowd-$n.conf"; done
bar() { under 'tool bar "Top bar"' "$1"; }
behind="4 more items, 1 needs attention"
arrow="toggle button \"$behind\" - Items that don't fit on the bar"
open_list() { walk --states 2> /dev/null | grep -qxF "      $arrow [pressed] actions=click"; }
closed_list() { walk --states 2> /dev/null | grep -qxF "      $arrow actions=click"; }
until_true() { for _ in $(seq 25); do "$@" && return; sleep 0.2; done; return 1; }
check "the arrow of a crowded bar says how many are behind it" tree_until bar "$arrow actions=click"
echo "What a screen reader finds of a crowded bar:"
sed -n '/^    tool bar "Top bar"/,/^    [^ t]/p' "$W/tree"
check "the sign of a shared screen is beside it" bar 'button "Screen sharing, Sharing" - Opens its details actions=click'
check "its list is closed, it says" closed_list
walk --press "$behind"
check "a reader's click on it opens the list, with its rows by name" tree_until under 'menu "More items"' 'menu item "First, Almost full" actions=click'
check "and the others in it" under 'menu "More items"' 'menu item "Test add-on, 42" actions=click'
check "its list is open, it says" open_list
walk --press "$behind"
check "a second click closes it" until_true closed_list
walk --press "$behind"
tree_until under 'menu "More items"' 'menu item "First, Almost full" actions=click'
walk --press "First, Almost full"
check "a reader's click on a row is a click on its pill" until_true [ -e "$W/opened" ]
check "and closes the list" until_true closed_list
walk --press "$behind"
for _ in $(seq 50); do [ "$(ctl focus | cut -f1,2)" = "$start_menu" ] && break; sleep 0.1; done
ctl key End > /dev/null
on_row() { reader=$(walk --focused 2> /dev/null); [ "$reader" = "$1" ]; }
until_true on_row 'menu item "Test add-on, 42"'
check "the reader's focus on the row the keys moved to (${reader:-nothing})" [ "$reader" = 'menu item "Test add-on, 42"' ]
for x in 500 501; do ctl pointer "$x" 400 > /dev/null; done
until_true on_row ""
check "none once the pointer moves over the list (${reader:-nothing})" [ -z "$reader" ]
ctl key End > /dev/null
until_true on_row 'menu item "Test add-on, 42"'
ctl key Escape > /dev/null
check "Escape closes the list" until_true closed_list
until_true on_row ""
check "no focus left in the panel then (${reader:-nothing})" [ -z "$reader" ]
walk --press "$behind"
until_true open_list
ctl key End > /dev/null
until_true on_row 'menu item "Test add-on, 42"'
ctl resize HEADLESS-1 1024x760 > /dev/null # the bar is made anew, and the list goes with it
until_true closed_list
walk --press "$behind"
until_true open_list
on_row ""
check "opened anew the list has no row lit (${reader:-nothing})" [ -z "$reader" ]
rm "$W"/addons/crowd-*.conf
no_arrow() { ! grep -qE 'more items?|"More items"' "$W/tree"; }
check "no arrow and no list once there is room for everything" tree_until no_arrow
check "but the sign" bar 'button "Screen sharing, Sharing" - Opens its details actions=click'
ctl resize HEADLESS-1 1920x1080 > /dev/null

# quick settings (the Windows-style layout, YGG-20): the panel follows panel.conf at once; the D-Bus call Super+A makes opens it
printf 'layout = windows\n' > "$W/home/.config/yggdrasil/panel.conf"
for _ in $(seq 100); do
    ctl layers | awk -F'\t' '$2 == "yggdrasil-taskbar" && $5 != "0x0" { f = 1 } END { exit !f }' && break
    sleep 0.1
done
bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel ToggleQuickSettings > /dev/null
# Fylgja's readings first, then quick settings' own (the radios, the brightness), a second apart
for _ in $(seq 100); do
    walk > "$W/tree" 2> /dev/null && grep -q '^      button "Wi-Fi, on' "$W/tree" && grep -q '^      slider "Brightness' "$W/tree" && break
    sleep 0.1
done
echo "What a screen reader finds of quick settings:"
sed -n '/^    dialog "Quick settings"/,$p' "$W/tree"
quick() { under 'dialog "Quick settings"' "$1"; }
check "quick settings, a dialog" grep -qxF '    dialog "Quick settings"' "$W/tree"
check "its Wi-Fi tile, on, with the network joined" quick 'button "Wi-Fi, on, connected to Example Home" - Turns Wi-Fi off actions=click'
check "the Wi-Fi tile's arrow, where it leads" quick 'button "Wi-Fi networks" - Opens the Wi-Fi page actions=click'
check "its Bluetooth tile, on" quick 'button "Bluetooth, on" - Turns Bluetooth off actions=click'
check "its Airplane mode tile, off" quick 'button "Airplane mode, off" actions=click'
check "the dots: the page of tiles shown" quick 'button "Tiles, page 1 of 2, shown" actions=click'
check "and the other page" quick 'button "Tiles, page 2 of 2" actions=click'
after_tiles() {
    sed -n '/^    dialog "Quick settings"/,$p' "$W/tree" | awk '
        /^      button "Tiles, page/ { dots = 1; next }
        /^      slider "Brightness/ { exit !dots }
        dots { exit 1 }'
}
check "the dots come after every tile, before the sliders" after_tiles
check "the brightness, a slider with its level" quick 'slider "Brightness, 70%"'
check "the volume, a slider with its level" quick 'slider "Volume, 64%"'
check "the volume's arrow" quick 'button "Sound output" - Opens the outputs and the volume mixer actions=click'
check "the gear" quick 'button "Settings" - Opens Settings actions=click'
unnamed() { ! grep -E '^ *[a-z ]+ ""( - .*)? actions=' "$W/tree" | grep -q .; }
check "no control without a name in quick settings" unnamed
walk --press "Wi-Fi networks"
for _ in $(seq 50); do
    walk > "$W/tree" 2> /dev/null && grep -q '^      button "Back"' "$W/tree" && grep -q '^      button "Library Guest' "$W/tree" && break
    sleep 0.1
done
check "a reader's click on the arrow opens the Wi-Fi page, with a way back" quick 'button "Back" actions=click'
check "a network in reach, with its state" quick 'button "Library Guest, open, signal 64%" - Connects to it actions=click'
check "one joined before" quick 'button "Cafe Corner, secured, saved, signal 52%" - Connects to it actions=click'
check "the network in use, read only" quick 'list item "Example Home, secured, connected, signal 86%"'
check "the page's switch" quick 'button "Wi-Fi, on, connected to Example Home" - Turns Wi-Fi off actions=click'
walk --press "Back"
main_page() { grep -q '^      button "Sound output"' "$W/tree"; }
check "a reader's click on Back" tree_until main_page
walk --press "Sound output"
output() { quick 'list item "Speakers, in use"'; }
check "the sound output in use, read only" tree_until output
ctl key Escape > /dev/null

# the countdown before a restart (YGG-652), as Agora asks for it: told with the way to stop it, the focus where Enter goes
restart() { bus call org.yggdrasil.Panel /Panel org.yggdrasil.Panel Restart > /dev/null; }
told() { grep -qE '^      label "Your computer will restart in 30 seconds. Press Escape to cancel, or Enter to restart now."' "$W/tree"; }
no_countdown() { ! grep -qF 'Restart?' "$W/tree"; }
restart
check "the countdown before a restart says the time left and how to stop it" tree_until told
check "as a question over everything" grep -qxF '    alert "Restart?" - Your apps will be asked to close first so you can save your work.' "$W/tree"
sed -n '/"Restart?"/,$p' "$W/tree"
check "its Cancel" grep -qxF '      button "Cancel" actions=click' "$W/tree"
check "its button that goes ahead" grep -qxF '      button "Restart now" actions=click' "$W/tree"
until_true on_row 'button "Restart now"'
check "the reader's focus where Enter goes (${reader:-nothing})" [ "$reader" = 'button "Restart now"' ]
told_again() { grep -qE '^      label "Your computer will restart in less than 20 seconds' "$W/tree"; }
for _ in $(seq 60); do walk > "$W/tree" 2> /dev/null && told_again && break; sleep 0.2; done
check "the time left is told again as it gets short" told_again
ctl key Escape > /dev/null
check "Escape stops it" tree_until no_countdown
until_true on_row ""
check "no focus left in the panel then (${reader:-nothing})" [ -z "$reader" ]
restart
check "asked again it counts anew" tree_until told
walk --press "Cancel"
check "a reader's click on Cancel stops it" tree_until no_countdown
check "nothing was asked to restart" [ ! -e "$W/logout-asked" ]

running() { kill -0 "$panel_pid" 2> /dev/null; }
check "the panel is still running" running
[ "$fails" = 0 ] && { echo "panel_a11y.sh: passed"; exit 0; }
echo "panel_a11y.sh: $fails failed; the panel's log:"
tail -20 "$W/panel.log"
exit 1

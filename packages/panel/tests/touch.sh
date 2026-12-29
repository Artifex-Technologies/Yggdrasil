#!/bin/bash
# The panel with a finger (YGG-79, YGG-147): every tap after a popover closed under the finger still counts, a popover goes when
# it is closed, and a long press on a dock app is its right click: the app's menu opens (without also tapping the app), its
# entries answer a tap, and its "Show windows" lists the app's windows, which a finger cannot rest on the icon to get. In the start
# menu a finger scrolls the list of apps without starting one, and a tap starts the app under it (YGG-619).
#
# Found on the laptop (2026-11-19 and 20): a tap outside a popover closes it while the finger is down, the compositor then sends
# no `up` for the gone surface, and the panel took the finger as still down and ignored the next touch (the dock "ignored
# clicks"); a long press on a dock app minimized it as its window list opened. And on 2026-11-25: a long press listed the
# windows, so a finger had no way to the app's menu (new window, close, keep in dock).
#
#   packages/panel/tests/touch.sh [path/to/yggdrasil-panel]
#       default panel: target/debug/yggdrasil-panel; Yggdrasil's compositor: $YGGDRASIL_COMPOSITOR, else
#       target/debug/yggdrasil-compositor
#   TOUCH_APP=/usr/bin/yggdrasil-calculator ... also the window list, with that program's window (its icon is found in the dock;
#       TOUCH_APP_X and TOUCH_APP_Y put the finger elsewhere)
#
# The dock shows two apps of the test's own, pinned and never started (desktop entries in the test's home folder), so the menu
# is checked with no program running: the first app's last entry, Remove from dock, is tapped and the dock file must change (the
# second stays pinned: with none left the dock would fall back to the system's list).
#
# Runs in Yggdrasil's compositor in its headless mode with its own runtime folder, Wayland socket, session bus and home folder,
# and an empty folder in place of /dev/input (YGGDRASIL_PANEL_INPUT: the panel never reads the computer's mice), of /proc
# (YGGDRASIL_PANEL_PROC: a full drive of the computer's brings no pop-up) and of the integration files (YGGDRASIL_PANEL_ADDONS:
# the computer's add-ons are never run, and a warning of its security monitor brings no pop-up); WAYLAND_DISPLAY, DISPLAY and the
# rest are cleared first, so it never touches the running desktop. Needs dbus-daemon.
# Exit status: 0 passed, 1 failed, 2 something needed is missing.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
panel=$(realpath -m "${1:-$repo/target/debug/yggdrasil-panel}")
comp=$(realpath -m "${YGGDRASIL_COMPOSITOR:-$repo/target/debug/yggdrasil-compositor}")
for b in "$panel" "$comp"; do [ -x "$b" ] || { echo "touch.sh: missing $b (cargo build it first)"; exit 2; }; done
command -v dbus-daemon > /dev/null || { echo "touch.sh: needs dbus-daemon"; exit 2; }

W=$(mktemp -d "${TMPDIR:-/tmp}/ygg-touch.XXXXXX")
mkdir -p "$W/run" "$W/home" "$W/input" "$W/proc" "$W/addons"
chmod 0700 "$W/run"
export HOME=$W/home XDG_RUNTIME_DIR=$W/run XDG_CONFIG_HOME=$W/home/.config YGGDRASIL_PANEL_INPUT=$W/input
export YGGDRASIL_PANEL_ADDONS=$W/addons YGGDRASIL_PANEL_PROC=$W/proc
export LIBGL_ALWAYS_SOFTWARE=1 NO_AT_BRIDGE=1 XDG_CURRENT_DESKTOP=Yggdrasil XDG_SESSION_TYPE=wayland
unset WAYLAND_DISPLAY DISPLAY HYPRLAND_INSTANCE_SIGNATURE DBUS_SESSION_BUS_ADDRESS
export DBUS_SYSTEM_BUS_ADDRESS=unix:path=$W/no-system-bus
mkdir -p "$W/home/.config/yggdrasil" "$W/home/.local/share/applications"
for a in touch-test touch-keep; do
    printf '[Desktop Entry]\nType=Application\nName=%s\nExec=/bin/true\n' "$a" > "$W/home/.local/share/applications/$a.desktop"
done
printf 'touch-test\ntouch-keep\n' > "$W/home/.config/yggdrasil/dock"
# sixty apps for the start menu's list, whose names come before any other's; each notes that it was started
for n in $(seq -w 60); do
    printf '[Desktop Entry]\nType=Application\nName=00 App %s\nExec=touch %s\n' "$n" "$W/started-$n" \
        > "$W/home/.local/share/applications/touch-list-$n.desktop"
done
cat > "$W/bus.conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN" "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig><type>session</type><listen>unix:path=$W/bus</listen>
<policy context="default"><allow send_destination="*" eavesdrop="true"/><allow eavesdrop="true"/><allow own="*"/></policy></busconfig>
EOF
dbus-daemon --config-file="$W/bus.conf" --nofork > /dev/null 2>&1 &
pids=($!)
trap 'kill "${pids[@]}" 2>/dev/null; wait 2>/dev/null; rm -rf "$W"' EXIT
for _ in $(seq 50); do [ -S "$W/bus" ] && break; sleep 0.1; done
export DBUS_SESSION_BUS_ADDRESS=unix:path=$W/bus

ctl() { "$comp" ctl "$@"; }
"$comp" --headless --size 1920x1080 > "$W/compositor.log" 2>&1 &
pids+=($!)
for _ in $(seq 100); do ctl outputs > /dev/null 2>&1 && break; sleep 0.1; done
for s in "$W"/run/wayland-*; do [[ $s =~ /wayland-[0-9]+$ ]] && export WAYLAND_DISPLAY=${s##*/}; done
[ -n "${WAYLAND_DISPLAY:-}" ] || { echo "touch.sh: the compositor did not start"; cat "$W/compositor.log"; exit 1; }
"$panel" > "$W/panel.log" 2>&1 &
pids+=($!)
for _ in $(seq 300); do ctl layers 2>/dev/null | grep -q yggdrasil-dock && break; sleep 0.1; done
ctl layers | grep -q yggdrasil-dock || { echo "touch.sh: the panel did not start"; tail -20 "$W/panel.log"; exit 1; }

fails=0
popup() { ctl layers | grep -q yggdrasil-popup && echo open || echo closed; }
expect() { # expect open|closed WHAT
    sleep 0.8
    local got
    got=$(popup)
    if [ "$got" = "$1" ]; then echo "ok    $2: popover $got"; else echo "FAIL  $2: popover $got, expected $1"; fails=$((fails + 1)); fi
}
tap() { ctl touch-down 0 "$1" "$2" > /dev/null; sleep 0.12; ctl touch-up 0 > /dev/null; }
hold() { ctl touch-down 0 "$1" "$2" > /dev/null; sleep 1.6; ctl touch-up 0 > /dev/null; }
pull() { ctl touch-down 0 960 10 > /dev/null; sleep 0.1; ctl touch-move 0 960 150 > /dev/null; sleep 0.1
    ctl touch-move 0 960 400 > /dev/null; sleep 0.1; ctl touch-up 0 > /dev/null; }
check() { # check WHAT STATUS: 0 passed
    if [ "$2" = 0 ]; then echo "ok    $1"; else echo "FAIL  $1"; fails=$((fails + 1)); fi
}
# a layer surface's place and size (`ctl layers`: tab-separated output, namespace, layer, X,Y, WxH, keyboard): "X Y W H"
layer() { ctl layers | awk -F'\t' -v n="$1" '$2 == n { split($4, p, ","); split($5, s, "x"); print p[1], p[2], s[1], s[2]; exit }'; }
# the centre of the dock's Nth icon (0: the first): what is kept free for icons that grow under the pointer (41 px at the side, 17
# above), the dock's padding (14 px at the side, 9 above), 44 px icons 10 px apart
icon() { local x y; read -r x y _ < <(layer yggdrasil-dock); echo $((x + 41 + 14 + $1 * 54 + 22)) $((y + 17 + 9 + 22)); }
# the lower edge of the open popover: the dock's menus and the window list hang 4 px above it
popup_bottom() { local y h; read -r _ y _ h < <(layer yggdrasil-popup); echo $((y + h)); }
# the window of app id $app is minimized (`ctl clients`: tab-separated id, app id, title, place, size, desktop, states, ...)
minimized() { ctl clients | awk -F'\t' -v a="$app" '$2 == a { print $7 }' | grep -q minimized; }
# the first test app is out of the dock file, the second still in it
unpinned() { ! grep -qx touch-test "$1" && grep -qx touch-keep "$1"; }

# the seat gets its touch screen with the first touch, and the panel starts listening a moment later (later still while it is
# starting on a busy computer: two taps on the empty desktop were now and then not enough): taps on the empty desktop and the
# start button until the start menu opens, then one away
for _ in $(seq 10); do
    tap 300 600; sleep 1
    tap 22 14; sleep 0.8
    if [ "$(popup)" = open ]; then tap 1500 600; sleep 0.8; break; fi
done
tap 22 14; expect open "a tap on the start button"
tap 1500 600; expect closed "a tap away (right of the start menu)"
tap 22 14; expect open "the next tap on the start button (the one that was ignored)"
tap 1500 600; expect closed "a tap away"
pull; expect open "pulling the notch down"
tap 300 600; expect closed "a tap away"
tap 960 12; expect open "a tap on the notch"
tap 300 600; expect closed "a tap away"

# the start menu's list: a tap starts the app under the finger, a finger that moves scrolls the list under it and starts none
rows() { # rows: starts the app at the list's place with a tap; its number (0: none)
    local f n=0
    for _ in $(seq 30); do
        for f in "$W"/started-*; do [ -e "$f" ] && n=$((10#${f##*-})) && rm "$f"; done
        [ "$n" != 0 ] && break
        sleep 0.1
    done
    echo "$n"
}
lx=200 ly=468
tap 22 14; expect open "the start menu, for its list"
tap $lx $ly; before=$(rows); expect closed "a tap on an app"
[ "$before" -gt 0 ]; check "the tap started the app under the finger (App $before)" $?
tap 22 14; expect open "the start menu again"
ctl touch-down 0 $lx $ly > /dev/null
for d in 20 60 100 140 180; do sleep 0.05; ctl touch-move 0 $lx $((ly - d)) > /dev/null; done
ctl touch-up 0 > /dev/null; expect open "a finger that moved over the list"
[ "$(rows)" = 0 ]; check "it started no app" $?
tap $lx $ly; after=$(rows)
# 180 px are five rows of 36
[ "$after" = $((before + 5)) ]; check "the list went along with it: five rows on is App $after" $?

# the test's own first app, pinned and not running: a long press opens its menu (an app with no windows has no window list, so
# the popover is the menu), and a tap on its last entry, Remove from dock, takes it out of the dock
read -r x y < <(icon 0)
hold "$x" "$y"; expect open "a long press on a pinned app that is not running: its menu"
bottom=$(popup_bottom)
# the menu's rows are 30 px from 6 px inside the card: the last one's middle is 4 + 6 + 15 px above the popover's edge
tap "$x" $((bottom - 25)); expect closed "a tap on the menu's Remove from dock"
unpinned "$W/home/.config/yggdrasil/dock"; check "Remove from dock took that app, and only that one, out of the dock file" $?

if [ -n "${TOUCH_APP:-}" ]; then
    "$TOUCH_APP" > /dev/null 2>&1 &
    pids+=($!)
    sleep 3
    # after the pinned app left in the dock and the line (11 px with the gap after it): its second icon
    read -r x y < <(icon 1)
    x=$((x + 11))
    x=${TOUCH_APP_X:-$x} y=${TOUCH_APP_Y:-$y}
    app=$(ctl clients | awk -F'\t' 'NR == 1 { print $2 }')
    win=$(ctl clients | awk -F'\t' 'NR == 1 { print $1 }')
    hold "$x" "$y"; expect open "a long press on its dock icon: its menu"
    ! minimized; check "the long press left the app as it was (not minimized)" $?
    tap 300 300; expect closed "a tap away"
    # minimized, the app comes back only through a tap: on its icon, or on its window in the list
    ctl minimize "$win" > /dev/null
    minimized; check "the app is minimized" $?
    hold "$x" "$y"; expect open "the next long press: its menu again"
    minimized; check "the long press did not bring the app back" $?
    bottom=$(popup_bottom)
    # Show windows, the first of a running app's five rows and a separator (9 px): 4 + 6 + 4 * 30 + 9 + 15 px above the edge
    tap "$x" $((bottom - 154)); expect open "a tap on Show windows: the window list"
    # its one window's tile: the card (a 176 px tile, 8 px around it) hangs 4 px above the edge, centred over the icon
    tap "$x" $((bottom - 100)); expect closed "a tap on its window in the list"
    ! minimized; check "the tap on its window brought the app back" $?
fi

if ! kill -0 "${pids[2]}" 2>/dev/null; then echo "FAIL  the panel died"; tail -20 "$W/panel.log"; exit 1; fi
if grep -q 'YGG-79' "$W/panel.log"; then echo "note  the panel removed a popup surface left with nothing to show:"; grep 'YGG-79' "$W/panel.log"; fi
[ "$fails" = 0 ] && { echo "touch.sh: passed"; exit 0; }
echo "touch.sh: $fails failed"
exit 1

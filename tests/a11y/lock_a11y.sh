#!/bin/bash
# The lock screen for screen readers (YGG-27): its accessibility tree read over AT-SPI the way Orca finds it.
#
# yggdrasil-lock describes itself to screen readers (packages/lock/src/a11y.rs, AccessKit over AT-SPI): the window "Screen
# locked", the password field (whose password; never what was typed) and a log of what it says, read out as it comes. This runs
# the lock's test build (feature test-auth: a stand-in password check, and keys typed by themselves) on Yggdrasil's compositor in
# its headless mode with an accessibility bus of its own, switched on as a screen reader does; the lock types a wrong password,
# whose check takes long, and the tree is read from the registry's desktop down (walk_atspi.py). It checks the window, the field,
# and the announcements: "Screen locked. Enter your password", "Checking" and "Wrong password". Then the on-screen keyboard
# (YGG-32): a reader's click on its button shows it, its keys are buttons named after the key, and a reader's clicks on the keys
# type the right password, which unlocks; what was typed is never in the tree.
#
#   tests/a11y/lock_a11y.sh [path/to/yggdrasil-lock]
#       default: target/debug/yggdrasil-lock built with `cargo build --features test-auth` in packages/lock (never a release
#       build: the stand-in check accepts YGGDRASIL_LOCK_TEST_PASSWORD); Yggdrasil's compositor: $YGGDRASIL_COMPOSITOR, else
#       target/debug/yggdrasil-compositor
#
# It never touches the running desktop: every program starts from an empty environment with the test's own runtime folder,
# Wayland socket, home folder, session bus and accessibility bus, no system bus (as panel_a11y.sh). The account is the
# system's "nobody", for its full name: the lock shows that, and has the password checked for the account's own name.
# Needs dbus-daemon, busctl, at-spi2-core and python-dbus.
# Exit status: 0 passed, 1 failed, 2 something needed is missing.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
lock=$(realpath -m "${1:-$repo/target/debug/yggdrasil-lock}")
comp=$(realpath -m "${YGGDRASIL_COMPOSITOR:-$repo/target/debug/yggdrasil-compositor}")
for b in "$lock" "$comp"; do [ -x "$b" ] || { echo "lock_a11y.sh: missing $b (cargo build --features test-auth in packages/lock first)"; exit 2; }; done
libexec() { local d; for d in /usr/lib /usr/libexec /usr/lib/at-spi2-core; do [ -x "$d/$1" ] && { echo "$d/$1"; return; }; done; }
launcher=$(libexec at-spi-bus-launcher)
registry=$(libexec at-spi2-registryd)
[ -n "$launcher" ] && [ -n "$registry" ] || { echo "lock_a11y.sh: needs at-spi2-core (at-spi-bus-launcher, at-spi2-registryd)"; exit 2; }
for t in dbus-daemon busctl python3; do command -v "$t" > /dev/null || { echo "lock_a11y.sh: needs $t"; exit 2; }; done
python3 -I -c 'import dbus' 2> /dev/null || { echo "lock_a11y.sh: needs python-dbus"; exit 2; }

# short: a socket's path must fit in 108 bytes
W=$(mktemp -d "${TMPDIR:-/tmp}/ygg-a11y.XXXXXX")
mkdir -p "$W/run" "$W/home/.config/yggdrasil" "$W/home/.local/share/applications" "$W/input"
chmod 0700 "$W/run"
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
[ -S "$W/bus" ] || { echo "lock_a11y.sh: the session bus did not start"; exit 1; }

# the accessibility bus, as a desktop session has it: the launcher owns org.a11y.Bus (GetAddress, IsEnabled) and starts the
# bus itself (a plain dbus-daemon, its socket in the runtime folder); the registry is the desktop that screen readers start from
"${in_test[@]}" ATSPI_DBUS_IMPLEMENTATION=dbus-daemon "$launcher" --launch-immediately > "$W/launcher.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do bus status org.a11y.Bus > /dev/null 2>&1 && break; sleep 0.1; done
A=$(bus call org.a11y.Bus /org/a11y/bus org.a11y.Bus GetAddress 2> /dev/null | sed -n 's/^s "\(.*\)"$/\1/p')
case "$A" in
    "unix:path=$W/"*) ;;
    *) echo "lock_a11y.sh: no accessibility bus of the test's own (got '$A')"; cat "$W/launcher.log"; exit 1 ;;
esac
a11y() { "${in_test[@]}" busctl --address="$A" "$@"; }
"${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" "$registry" > "$W/registry.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do a11y status org.a11y.atspi.Registry > /dev/null 2>&1 && break; sleep 0.1; done
a11y status org.a11y.atspi.Registry > /dev/null 2>&1 || { echo "lock_a11y.sh: the registry did not start"; cat "$W/registry.log"; exit 1; }

"${in_test[@]}" YGGDRASIL_COMPOSITOR_XWAYLAND=0 "$comp" --headless --size 1920x1080 > "$W/compositor.log" 2>&1 &
pids+=($!)
up=""
for _ in $(seq 100); do
    sock=$(sed -n 's/^WAYLAND_DISPLAY=//p' "$W/compositor.log" | head -1)
    ctl_sock=$(sed -n 's/^YGGDRASIL_COMPOSITOR_CTL=//p' "$W/compositor.log" | head -1)
    [ -n "$sock" ] && [ -S "$W/run/$sock" ] && [[ $ctl_sock == "$W/run/"* ]] && [ -S "$ctl_sock" ] && { up=1; break; }
    sleep 0.1
done
[ -n "$up" ] || { echo "lock_a11y.sh: the compositor did not start"; cat "$W/compositor.log"; exit 1; }


# a screen reader is running: accessibility is on before the lock starts, so the lock joins the registry at once
bus set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
full=$(getent passwd nobody | cut -d: -f5 | cut -d, -f1)
[ -n "$full" ] && [ "$full" != nobody ] || { echo "lock_a11y.sh: the account nobody has no full name here"; exit 2; }
# (a password's check waits for the file "answer")
"${in_test[@]}" USER=nobody WAYLAND_DISPLAY="$sock" YGGDRASIL_LOCK_TEST_PASSWORD=right YGGDRASIL_LOCK_TEST_KEYS=$'wrong\n' \
    YGGDRASIL_LOCK_TEST_GATE="$W/answer" "$lock" > "$W/lock.log" 2>&1 &
lock_pid=$!
pids+=($!)
# AccessKit names the application after the program's file
walk() { "${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" python3 -I "$here/walk_atspi.py" "$(basename "$lock")" "$@"; }
said() { # said WORDS: the tree once it has them
    for _ in $(seq 100); do
        walk > "$W/tree" 2> "$W/walk.log" && grep -q "\"$1\"" "$W/tree" && break
        sleep 0.2
    done
}
said "Checking"
touch "$W/answer"
said "Wrong password"
echo "What a screen reader finds of the lock screen:"
cat "$W/tree"
[ -s "$W/walk.log" ] && tail -5 "$W/walk.log"

fails=0
check() { # check WHAT COMMAND...: "ok" when the command succeeds, else "FAIL"
    local what=$1
    shift
    if "$@"; then echo "ok    $what"; else echo "FAIL  $what"; fails=$((fails + 1)); fi
}
check "the lock is locked" grep -qx locked "$W/lock.log"
check "the window" grep -qxF '  frame "Screen locked"' "$W/tree"
check "the password field, whose password it is" grep -qxF "    password text \"Password for $full\"" "$W/tree"
check "the log of what it says" grep -qxF '    log "Lock screen messages"' "$W/tree"
check "it said the screen is locked" grep -qxF '      list item "Screen locked. Enter your password"' "$W/tree"
check "it said that it is checking the password" grep -qxF '      list item "Checking"' "$W/tree"
check "it said the password was wrong" grep -qxF '      list item "Wrong password"' "$W/tree"
check "nothing typed is in the tree" bash -c "! grep -q wrong '$W/tree'"
check "the on-screen keyboard's button" grep -qxF '    button "Show the on-screen keyboard" actions=click' "$W/tree"
# a reader's click on it shows the keyboard: its keys are buttons
walk --press "Show the on-screen keyboard" 2>> "$W/walk.log"
for _ in $(seq 50); do
    walk > "$W/tree2" 2>> "$W/walk.log" && grep -q '"Enter"' "$W/tree2" && break
    sleep 0.2
done
echo "With the on-screen keyboard shown:"
grep -v '^      button "[^"]" ' "$W/tree2"
check "the button now hides it" grep -qxF '    button "Hide the on-screen keyboard" actions=click' "$W/tree2"
check "the keyboard's keys, as buttons in a group" grep -qxF '    panel "On-screen keyboard"' "$W/tree2"
for k in q 1 Shift Symbols Space Backspace Enter; do
    check "the key $k" grep -qxF "      button \"$k\" actions=click" "$W/tree2"
done
# a reader's clicks on the keys type the right password (r, i, g, h, t, Enter), and the lock ends
for k in r i g h t; do walk --press "$k" 2>> "$W/walk.log"; done
walk > "$W/tree3" 2>> "$W/walk.log"
check "nothing typed is in the tree after typing on the keys" bash -c "! grep -qE 'righ|[0-9]+ characters' '$W/tree3'"
walk --press Enter 2>> "$W/walk.log"
for _ in $(seq 50); do kill -0 "$lock_pid" 2> /dev/null || break; sleep 0.1; done
lock_status=running
kill -0 "$lock_pid" 2> /dev/null || { wait "$lock_pid"; lock_status=$?; }
check "the password typed with the keys unlocks (the lock ends with 0)" test "$lock_status" = 0
if [ "$fails" -gt 0 ]; then
    echo "$fails failed"
    tail -20 "$W/lock.log"
    exit 1
fi
echo "all passed"

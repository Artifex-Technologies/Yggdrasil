#!/bin/bash
# The installer for screen readers (YGG-269): every page of its --demo read over AT-SPI the way Orca finds it.
#
# The installer is an egui app: eframe describes its window to screen readers through AccessKit over AT-SPI, and what it draws
# by hand (Wi-Fi rows, disks, partitions, font cards, time zones, the step it is on) gives egui its role, name and state. This
# runs the installer's sample pages (`--demo PAGE`: sample disks, made-up networks and account, nothing installed or joined,
# NetworkManager never asked) one after the other on Yggdrasil's compositor in its headless mode, drawn in software, with an
# accessibility bus of its own switched on before the installer starts, as when Orca already runs; each page's tree is read
# from the registry's desktop down with each control's state (walk_atspi.py --states). On every page it checks that no entry,
# password field, combo box or dialog, and no control a reader can click, is left without a name, and that no node is of an
# unknown kind (egui's "unknown": a click target it was told nothing about); that the step indicator is in the tree as "Step N of 10" with the page's number; that what is chosen on the page is checked or
# selected (the language, the layout and fonts, the hidden network's security, the keyboard's arrangement and layout, the time
# zone, the disk, the way to install, the partition, the browser, the optional part); and that a greyed-out Next (or Install)
# says why in its description. The install under way (Installing, Done, a failure), the question when the window is closed
# meanwhile and the second window's offer are walked the same way (YGG-307), without a step where there is none. On a disk that holds Windows "Install alongside Windows" is a way to install, what it does its
# description; with too little free space beside Windows (the `-full` pages) the note on making room in Windows first is on
# the page. Then a reader's clicks: Firefox on the Browsers page becomes checked, and Erase the disk on the Disk page becomes
# checked and lets Next go on, and Show it in the second window answers.
#
#   tests/a11y/installer_a11y.sh [path/to/yggdrasil-installer]
#       default: target/debug/yggdrasil-installer (cargo build in packages/installer); Yggdrasil's compositor:
#       $YGGDRASIL_COMPOSITOR, else target/debug/yggdrasil-compositor
#       INSTALLER_A11Y_TREES=DIR keeps each page's tree in DIR (PAGE.tree), to compare a build with another
#
# It never touches the running desktop: every program starts from an empty environment with the test's own runtime folder,
# Wayland socket, home folder, session bus and accessibility bus, no system bus (as panel_a11y.sh). `--demo` never installs
# anything and never asks for an administrator password.
# Needs dbus-daemon, busctl, at-spi2-core, python-dbus and Mesa (the installer draws through EGL in software, llvmpipe).
# Exit status: 0 passed, 1 failed, 2 something needed is missing.
set -u
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
installer=$(realpath -m "${1:-$repo/target/debug/yggdrasil-installer}")
comp=$(realpath -m "${YGGDRASIL_COMPOSITOR:-$repo/target/debug/yggdrasil-compositor}")
for b in "$installer" "$comp"; do [ -x "$b" ] || { echo "installer_a11y.sh: missing $b (cargo build it first)"; exit 2; }; done
libexec() { local d; for d in /usr/lib /usr/libexec /usr/lib/at-spi2-core; do [ -x "$d/$1" ] && { echo "$d/$1"; return; }; done; }
launcher=$(libexec at-spi-bus-launcher)
registry=$(libexec at-spi2-registryd)
[ -n "$launcher" ] && [ -n "$registry" ] || { echo "installer_a11y.sh: needs at-spi2-core (at-spi-bus-launcher, at-spi2-registryd)"; exit 2; }
for t in dbus-daemon busctl python3; do command -v "$t" > /dev/null || { echo "installer_a11y.sh: needs $t"; exit 2; }; done
python3 -I -c 'import dbus' 2> /dev/null || { echo "installer_a11y.sh: needs python-dbus"; exit 2; }
mesa=/usr/share/glvnd/egl_vendor.d/50_mesa.json
[ -f "$mesa" ] || { echo "installer_a11y.sh: needs Mesa's EGL ($mesa)"; exit 2; }
keep=${INSTALLER_A11Y_TREES:-}
[ -z "$keep" ] || mkdir -p "$keep" || { echo "installer_a11y.sh: cannot make $keep"; exit 2; }

# short: a socket's path must fit in 108 bytes
W=$(mktemp -d "${TMPDIR:-/tmp}/ygg-a11y.XXXXXX")
mkdir -p "$W/run" "$W/home/.config/yggdrasil"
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
[ -S "$W/bus" ] || { echo "installer_a11y.sh: the session bus did not start"; exit 1; }

# the accessibility bus, as a desktop session has it: the launcher owns org.a11y.Bus (GetAddress, IsEnabled) and starts the
# bus itself (a plain dbus-daemon, its socket in the runtime folder); the registry is the desktop that screen readers start from
"${in_test[@]}" ATSPI_DBUS_IMPLEMENTATION=dbus-daemon "$launcher" --launch-immediately > "$W/launcher.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do bus status org.a11y.Bus > /dev/null 2>&1 && break; sleep 0.1; done
A=$(bus call org.a11y.Bus /org/a11y/bus org.a11y.Bus GetAddress 2> /dev/null | sed -n 's/^s "\(.*\)"$/\1/p')
case "$A" in
    "unix:path=$W/"*) ;;
    *) echo "installer_a11y.sh: no accessibility bus of the test's own (got '$A')"; cat "$W/launcher.log"; exit 1 ;;
esac
a11y() { "${in_test[@]}" busctl --address="$A" "$@"; }
"${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" "$registry" > "$W/registry.log" 2>&1 &
pids+=($!)
for _ in $(seq 50); do a11y status org.a11y.atspi.Registry > /dev/null 2>&1 && break; sleep 0.1; done
a11y status org.a11y.atspi.Registry > /dev/null 2>&1 || { echo "installer_a11y.sh: the registry did not start"; cat "$W/registry.log"; exit 1; }

"${in_test[@]}" YGGDRASIL_COMPOSITOR_XWAYLAND=0 "$comp" --headless --size 1600x900 > "$W/compositor.log" 2>&1 &
pids+=($!)
up=""
for _ in $(seq 100); do
    sock=$(sed -n 's/^WAYLAND_DISPLAY=//p' "$W/compositor.log" | head -1)
    ctl_sock=$(sed -n 's/^YGGDRASIL_COMPOSITOR_CTL=//p' "$W/compositor.log" | head -1)
    [ -n "$sock" ] && [ -S "$W/run/$sock" ] && [[ $ctl_sock == "$W/run/"* ]] && [ -S "$ctl_sock" ] && { up=1; break; }
    sleep 0.1
done
[ -n "$up" ] || { echo "installer_a11y.sh: the compositor did not start"; cat "$W/compositor.log"; exit 1; }
ctl() { "${in_test[@]}" "$comp" ctl --socket "$ctl_sock" "$@"; }

# a screen reader is running: accessibility is on before the installer starts
bus set-property org.a11y.Bus /org/a11y/bus org.a11y.Status IsEnabled b true
# AccessKit names the application after the program's file; the tree with each control's state
walk() { "${in_test[@]}" AT_SPI_BUS_ADDRESS="$A" python3 -I "$here/walk_atspi.py" "$(basename "$installer")" "$@"; }
# walk_until FILE PATTERN: the tree into FILE, again until a line of it is PATTERN (a grep -E pattern for the whole line)
walk_until() {
    for _ in $(seq 50); do
        walk --states > "$1" 2>> "$W/walk.log" && grep -qxE "$2" "$1" && return 0
        sleep 0.2
    done
    return 1
}

fails=0
check() { # check WHAT COMMAND...: "ok" when the command succeeds, else "FAIL"
    local what=$1
    shift
    if "$@"; then echo "ok    $what"; else echo "FAIL  $what"; fails=$((fails + 1)); fi
}
has() { grep -qxE "$2" "$1"; }
lacks() { ! grep -qxE "$2" "$1"; }
# a node a reader cannot name: an entry, a password field, a combo box, a dialog or a slider without a name, any control a reader can
# click without one (a scroll bar's name is empty everywhere), or a node of no known role ("unknown": egui was not told what
# it is, or "role N": a role walk_atspi.py does not know)
unnamed() {
    ! grep -E '^ *(entry|password text|combo box|dialog|slider|spin button) ""' "$1" | grep -q . &&
        ! grep -E '^ *[a-z ]+ ""( - .*)?( \[[a-z,]+\])?( value=[^ ]+ range=[^ ]+)? actions=' "$1" | grep -v '^ *scroll bar ' | grep -q . &&
        ! grep -qE '^ *(unknown|role [0-9]+) ' "$1"
}
# a greyed-out Next, Skip or Install says why: its description
next_says_why() { ! grep -E '^ *button "(Next|Skip|Install)"( \[[a-z,]*disabled[a-z,]*\])? actions=' "$1" | grep -q disabled; }

installer_pid=""
# show PAGE: the installer's sample PAGE, until its window's buttons (Installing has none: its heading) are in its tree, and a second more (a list scrolls to what
# is chosen in it in its first frames); the tree in $W/PAGE.tree
show() {
    local page=$1 shown=""
    "${in_test[@]}" USER=example WAYLAND_DISPLAY="$sock" LIBGL_ALWAYS_SOFTWARE=1 __EGL_VENDOR_LIBRARY_FILENAMES="$mesa" \
        WGPU_BACKEND=gl "$installer" --demo "$page" > "$W/$page.log" 2>&1 &
    installer_pid=$!
    pids+=($!)
    for _ in $(seq 1200); do
        ctl windows 2> /dev/null | awk -F'\t' '$1 == "yggdrasil-installer" && $4 != "0x0" { f = 1 } END { exit !f }' &&
            { shown=1; break; }
        kill -0 "$installer_pid" 2> /dev/null || break
        sleep 0.1
    done
    [ -n "$shown" ] || { echo "installer_a11y.sh: the installer's window did not show (--demo $page)"; tail -20 "$W/$page.log"; return 1; }
    for _ in $(seq 100); do
        walk --states > "$W/$page.tree" 2>> "$W/walk.log" && grep -qE '^ +(button "Close"|label "Installing")' "$W/$page.tree" && break
        sleep 0.2
    done
    # a reader is told only what is in sight: the page with the hint, both disks and the partitions is longer than the usual window
    [ "$page" != disk-manual-full ] ||
        ctl place "$(ctl clients | awk -F'\t' '$2 == "yggdrasil-installer" { print $1; exit }')" 100 20 1100 860 > /dev/null
    sleep 1
    walk --states > "$W/$page.tree" 2>> "$W/walk.log"
    [ -z "$keep" ] || cp "$W/$page.tree" "$keep/$page.tree"
}
# done_with: the installer of this page ended, and gone from the registry before the next one starts
done_with() {
    kill "$installer_pid" 2> /dev/null
    wait "$installer_pid" 2> /dev/null
    for _ in $(seq 50); do walk > /dev/null 2>&1 || break; sleep 0.1; done
}

running() { kill -0 "$installer_pid" 2> /dev/null; }
shown_tree=""
# PAGE STEP: each sample page, and the number of its step among the ten (0: a page after them, or a window of its own)
for p in welcome:1 appearance:2 network:3 network-hidden:3 error-network-password-refused:3 error-network-password-short:3 keyboard:4 timezone:5 disk:6 disk-manual:6 disk-erase:6 disk-erase-battery:6 \
    disk-beside:6 disk-beside-full:6 disk-beside-shrink:6 disk-beside-shrink-ask:6 disk-beside-refused:6 disk-manual-full:6 disk-manual-shrink:6 \
    account:7 error-account-passwords-differ:7 browsers:8 extras:9 summary:10 summary-beside:10 summary-beside-shrink:10 \
    summary-battery:10 summary-started:10 installing:0 done:0 failed:0 close:7 already-running:0; do
    page=${p%:*}
    step=${p#*:}
    echo "--demo $page"
    if ! show "$page"; then
        fails=$((fails + 1))
        done_with
        continue
    fi
    t=$W/$page.tree
    check "$page: the window, named after its title" has "$t" '  frame "Install"'
    check "$page: no entry, field, combo box, dialog or control without a name, no unknown node" unnamed "$t"
    if [ "$step" = 0 ]; then
        check "$page: no step indicator" lacks "$t" ' +label "Step [0-9]+ of 10"'
    else
        check "$page: the step indicator, Step $step of 10" has "$t" " +label \"Step $step of 10\""
    fi
    check "$page: a greyed-out Next says why" next_says_why "$t"
    case $page in
        welcome)
            check "$page: the search over the languages, named" has "$t" ' +entry "Search languages" actions=.*'
            check "$page: the languages, a list" has "$t" ' +list box "Language"'
            check "$page: the language chosen, selected" has "$t" ' +list item "English \(United States\)   \(en_US\.UTF-8\)" \[selected\] actions=click'
            ;;
        appearance)
            check "$page: the layout chosen, checked" has "$t" ' +radio button "macOS-style" \[checked\] actions=click'
            check "$page: the other layout, not checked" has "$t" ' +radio button "Windows-style" actions=click'
            # the font cards only when the computer has fonts to choose from (find_choices, through fontconfig): then the
            # page has its Font heading
            if grep -qxE ' +label "Font"' "$t"; then
                check "$page: the text font chosen, checked" has "$t" ' +radio button "Atkinson Hyperlegible" - .* \[checked\] actions=click'
                check "$page: the code font chosen, checked" has "$t" ' +radio button "Atkinson Hyperlegible Mono" - .* \[checked\] actions=click'
                check "$page: a font not chosen, described, not checked" has "$t" ' +radio button "Lexend" - [^[]+ actions=click'
            else
                echo "note  no font cards here (the medium's fonts are not on this computer)"
            fi
            ;;
        network)
            check "$page: a Wi-Fi network, a button named after it" has "$t" ' +button "Example-5G" - Secured, 4 of 4 bars actions=click'
            check "$page: an open one" has "$t" ' +button "Example-Guest" - Open, 3 of 4 bars actions=click'
            check "$page: the hidden network's row" has "$t" ' +button "Hidden network…" actions=click'
            ;;
        network-hidden)
            check "$page: the hidden network's name field" has "$t" ' +entry "Network name" actions=.*'
            check "$page: its password field" has "$t" ' +password text "Password" actions=.*'
            check "$page: the security chosen, checked" has "$t" ' +radio button "WPA/WPA2/WPA3 Personal" \[checked\] actions=click'
            check "$page: the other security, not checked" has "$t" ' +radio button "None" actions=click'
            check "$page: the real address, ticked" has "$t" " +check box \"Use your computer's real address .*\" \[checked\] actions=click"
            ;;
        error-network-password-refused)
            check "$page: the password field, still open, what is wrong with it its description" \
                has "$t" ' +password text "Password for “Example-5G”" - The password wasn.t accepted\. Nothing was saved\. Check it and try again\. actions=.*'
            check "$page: and on the page, under the field" \
                has "$t" ' +label "The password wasn.t accepted\. Nothing was saved\. Check it and try again\."'
            # a hidden network: its name is asked for once it was left empty, not as the form opens
            walk --press "Hidden network…" 2>> "$W/walk.log"
            walk_until "$W/hidden2.tree" ' +entry "Network name" .*'
            check "$page: a hidden network's form just opened marks nothing" has "$W/hidden2.tree" ' +entry "Network name" actions=.*'
            ctl key Tab > /dev/null
            walk_until "$W/hidden2.tree" ' +entry "Network name" - .*'
            check "$page: its name left empty, what it needs its description" \
                has "$W/hidden2.tree" " +entry \"Network name\" - Enter the network's name actions=.*"
            ;;
        error-network-password-short)
            check "$page: the password field, still open, why it cannot be one its description" \
                has "$t" ' +password text "Password for “Example-5G”" - This password is too short\. Wi-Fi passwords have at least 8 characters\. actions=.*'
            check "$page: and on the page, under the field" \
                has "$t" ' +label "This password is too short\. Wi-Fi passwords have at least 8 characters\."'
            ;;
        keyboard)
            check "$page: the arrangement chosen, checked" has "$t" ' +radio button "QWERTY" - Most keyboards \[checked\] actions=click'
            check "$page: another arrangement, not checked" has "$t" ' +radio button "AZERTY" - French, Belgian actions=click'
            check "$page: the keyboards, a list" has "$t" ' +list box "Keyboard layout"'
            # the keyboards are XKB's (xkeyboard-config's list)
            if [ -f /usr/share/X11/xkb/rules/base.lst ]; then
                check "$page: the keyboard chosen, selected" has "$t" ' +list item "[^"]*\(us\)" \[selected\] actions=click'
            else
                echo "note  no keyboard list here (no /usr/share/X11/xkb/rules/base.lst)"
            fi
            check "$page: the box to try it, named" has "$t" ' +entry "Try your keyboard here" actions=.*'
            ;;
        timezone)
            check "$page: the search field, named" has "$t" ' +entry "Search time zones" actions=.*'
            check "$page: the zoom buttons" has "$t" ' +button "Zoom in" actions=click'
            check "$page: and" has "$t" ' +button "Zoom out"( \[disabled\])?( actions=click)?'
            check "$page: the time zones, a list" has "$t" ' +list box "Time zones"'
            # the zones are the system's tz database's
            if [ -f /usr/share/zoneinfo/zone.tab ]; then
                check "$page: the zone chosen, selected, its offset, cities and time the description" \
                    has "$t" ' +list item "Mountain Time \(US & Canada\)" - UTC-07:00 · Denver.* \[selected\] actions=click'
            else
                echo "note  no time zones here (no /usr/share/zoneinfo/zone.tab)"
            fi
            ;;
        disk)
            check "$page: the disk chosen, checked, told apart by its description" \
                has "$t" ' +radio button "Sample NVMe 1TB, 932 GB" - /dev/nvme0n1 · NVMe · Windows \(NTFS 400 GB\), Recovery, EFI \[checked\] actions=click'
            check "$page: the other disk, not checked" has "$t" ' +radio button "Sample SSD 512GB, 477 GB" - /dev/sda · SATA · empty actions=click'
            check "$page: the ways to install, none chosen yet, beside Windows first, what it does its description" \
                has "$t" ' +radio button "Install alongside Windows" - .* will use the 530 GB of free space\. Windows and your files stay as they are\. actions=click'
            check "$page: and" has "$t" ' +radio button "Erase the disk" - .* actions=click'
            check "$page: and" has "$t" ' +radio button "Choose partitions" - .* actions=click'
            check "$page: the encryption password fields, named" has "$t" ' +password text "Encryption password" actions=.*'
            check "$page: and" has "$t" ' +password text "Confirm encryption password" actions=.*'
            check "$page: Next says why it waits" \
                has "$t" ' +button "Next" - Choose how to install \[disabled\] actions=click'
            ;;
        disk-manual)
            check "$page: the disk chosen, checked" has "$t" ' +radio button "Sample NVMe 1TB, 932 GB" - .* \[checked\] actions=click'
            check "$page: the way to install chosen, checked" has "$t" ' +radio button "Choose partitions" - .* \[checked\] actions=click'
            check "$page: the partitions, a list" has "$t" ' +list box "Partitions"'
            check "$page: a partition, named, what is on it the description" \
                has "$t" ' +list item "/dev/nvme0n1p3, 400 GB" - Windows \(NTFS\) actions=click'
            check "$page: the partition chosen, selected" has "$t" ' +list item "New partition, [0-9]+ GB" - created during installation, as /, formatted \[selected\] actions=click'
            check "$page: the bar over the list, a picture with its pieces in words" \
                has "$t" ' +image "The disk from start to end" - /dev/nvme0n1p1, .*; /dev/nvme0n1p3, Windows \(NTFS\), 400 GB; .*new partition, [0-9]+ GB.*'
            check "$page: its use, a combo box named after its label" has "$t" ' +combo box "Use as"( - .*)? actions=.*'
            check "$page: its file system, a combo box" has "$t" ' +combo box "File system"( - .*)? actions=.*'
            ;;
        disk-erase)
            check "$page: the question, a dialog named after it" has "$t" ' +dialog "Erase Sample NVMe 1TB \(932 GB\) and install [^"]+\?"'
            check "$page: the way to install chosen, checked" has "$t" ' +radio button "Erase the disk" - .* \[checked\] actions=click'
            check "$page: no note on the battery" lacks "$t" ' +label "Your computer is running on battery power\..*"'
            ;;
        disk-erase-battery)
            check "$page: the question, a dialog named after it" has "$t" ' +dialog "Erase Sample NVMe 1TB \(932 GB\) and install [^"]+\?"'
            check "$page: the note to plug in the charger, in it" has "$t" ' +label "Your computer is running on battery power\. Plug in the charger .*"'
            check "$page: its button does not wait on it" has "$t" ' +button "Erase and install" actions=click'
            ;;
        disk-beside)
            check "$page: the way to install chosen, checked" \
                has "$t" ' +radio button "Install alongside Windows" - .* will use the 530 GB of free space\. Windows and your files stay as they are\. \[checked\] actions=click'
            check "$page: what it does and how each of the two starts, said on the page" \
                has "$t" ' +label ".* will use the 530 GB of free space\. Windows and your files stay as they are\. (Each time your computer starts, you can choose .* or Windows|.* To choose Windows, hold the space bar while your computer starts)\."'
            check "$page: no note on making room" lacks "$t" ' +label ".*choose Shrink Volume.*"'
            check "$page: Next goes on" has "$t" ' +button "Next" actions=click'
            ;;
        disk-beside-full)
            check "$page: the way to install chosen, checked, why it cannot yet its description" \
                has "$t" ' +radio button "Install alongside Windows" - Needs [0-9]+ GB of free space in one piece\. The largest on this disk is 5\.0 GB\. \[checked\] actions=click'
            check "$page: how to make room in Windows, on the page" \
                has "$t" ' +label "You need [0-9]+ GB of free space in one piece, and the largest on this disk is 5\.0 GB\. To make room, start Windows and turn off Fast Startup.*powercfg /h off.*Disk Management, right-click C:, choose Shrink Volume, and enter at least [0-9]+ MB\..*"'
            check "$page: Next says why it waits" \
                has "$t" ' +button "Next" - Not enough free space \[disabled\] actions=click'
            ;;
        disk-beside-shrink)
            check "$page: the way to install chosen, checked, Windows shrunk its description" \
                has "$t" " +radio button \"Install alongside Windows\" - The Windows C: drive goes from 925 GB to 600 GB, and .* gets 325 GB\\. Windows will check its disk the next time it starts\\. \\[checked\\] actions=click"
            check "$page: the same in a field beside it" \
                has "$t" " +spin button \"Space for [^\"]+\" - The Windows C: drive goes from 925 GB to 600 GB, .* value=325 range=30\\.\\.725( actions=.*)?"
            check "$page: the room for the new system, a slider named, its value and range, what it does its description" \
                has "$t" " +slider \"Space for [^\"]+\" - The Windows C: drive goes from 925 GB to 600 GB, and .* gets 325 GB\\. Windows will check its disk the next time it starts\\. value=325 range=30\\.\\.725( actions=.*)?"
            check "$page: what is shrunk and why, said on the page" \
                has "$t" " +label \"There isn't enough free space, so the Windows C: drive \\(/dev/nvme0n1p3, 925 GB, 180 GB used\\) will be made smaller\\. .*\""
            check "$page: no note on making room" lacks "$t" ' +label ".*choose Shrink Volume.*"'
            check "$page: Next goes on" has "$t" ' +button "Next" actions=click'
            ;;
        disk-beside-shrink-ask)
            check "$page: the question, a dialog named after it" has "$t" ' +dialog "Shrink Windows and install alongside it on Sample NVMe 1TB \(932 GB\)\?"'
            check "$page: what it does, in it" has "$t" " +label \"The Windows C: drive goes from 925 GB to 600 GB, and .* gets 325 GB\\. Windows will check its disk the next time it starts\\. The Windows partition is checked again first\\. .*\""
            check "$page: its button says Windows is shrunk" has "$t" ' +button "Shrink Windows and install" actions=click'
            ;;
        disk-beside-refused)
            check "$page: the way to install chosen, checked, why Windows cannot be shrunk its description" \
                has "$t" " +radio button \"Install alongside Windows\" - Needs [0-9]+ GB of free space in one piece\. The largest on this disk is 5\.0 GB\\. Can't shrink the Windows C: drive right now: Windows is hibernated or was shut down with Fast Startup on, .*powercfg /h off.* \\[checked\\] actions=click"
            check "$page: the reason above how to make room in Windows, its Fast Startup steps once, on the page" \
                has "$t" " +label \"Can't shrink the Windows C: drive right now: Windows is hibernated .*powercfg /h off.*\\. You need [0-9]+ GB of free space in one piece, and the largest on this disk is 5\\.0 GB\\. You can also make room in Windows yourself\\. After those steps, open Disk Management, right-click C:, choose Shrink Volume.*\""
            check "$page: no slider" lacks "$t" ' +slider .*'
            check "$page: Next says why it waits" \
                has "$t" ' +button "Next" - Not enough free space \[disabled\] actions=click'
            ;;
        disk-manual-full)
            check "$page: the way to install chosen, checked" has "$t" ' +radio button "Choose partitions" - .* \[checked\] actions=click'
            check "$page: how to make room in Windows, on the page" has "$t" ' +label ".* To make room, start Windows and .*Shrink Volume.*"'
            check "$page: the partitions, a list, what they still miss its description" \
                has "$t" ' +list box "Partitions" - Choose a partition for /, the system'
            check "$page: and on the page" has "$t" ' +label "Choose a partition for /, the system"'
            ;;
        disk-manual-shrink)
            check "$page: Windows' partition chosen, its new size and the old one" \
                has "$t" ' +list item "/dev/nvme0n1p3, 600 GB" - Windows \(NTFS\) · shrunk from 925 GB \[selected\] actions=click'
            check "$page: the room made" has "$t" ' +list item "Free space, 325 GB" - .*'
            for w in slider 'spin button'; do
                check "$page: its size, a $w named, what it does its description" \
                    has "$t" " +$w \"Size of Windows\" - The Windows C: drive goes from 925 GB to 600 GB\\. Windows will check its disk the next time it starts\\. value=600 range=200\\.\\.925( actions=.*)?"
            done
            check "$page: the way back" has "$t" ' +button "Keep Windows at its current size" actions=click'
            ;;
        account)
            for f in "Your name" "Account name" "Computer name"; do
                check "$page: the field $f, named after its label" has "$t" " +entry \"$f\" actions=.*"
            done
            check "$page: the password, named after its label" has "$t" ' +password text "Password" actions=.*'
            check "$page: and again" has "$t" ' +password text "Confirm password" actions=.*'
            ;;
        error-account-passwords-differ)
            check "$page: the second password, what is wrong with it its description" \
                has "$t" ' +password text "Confirm password" - The passwords don.t match actions=.*'
            check "$page: and on the page, under the field" has "$t" ' +label "The passwords don.t match"'
            check "$page: the first one, nothing wrong with it" has "$t" ' +password text "Password" actions=.*'
            check "$page: Next says why it waits" has "$t" ' +button "Next" - The passwords don.t match \[disabled\] actions=click'
            ;;
        browsers)
            check "$page: the browser chosen, a check box, checked" has "$t" ' +check box "Vivaldi" - .* \[checked\] actions=click'
            check "$page: one not chosen" has "$t" ' +check box "Firefox" - .* actions=click'
            # a reader's click chooses Firefox, and the default browser can then be chosen
            walk --press "Firefox" 2>> "$W/walk.log"
            walk_until "$W/browsers2.tree" ' +check box "Firefox" - .* \[checked\] actions=click'
            check "$page: a reader's click chooses a browser, and it says so" has "$W/browsers2.tree" ' +check box "Firefox" - .* \[checked\] actions=click'
            check "$page: the default browser, a radio button named after the browser" \
                has "$W/browsers2.tree" ' +radio button "Vivaldi as the default browser" \[checked\] actions=click'
            check "$page: no control without a name after it" unnamed "$W/browsers2.tree"
            ;;
        extras)
            check "$page: the part chosen, a check box, checked" has "$t" ' +check box "Sarina" - Your local AI assistant \[checked\] actions=click'
            check "$page: one not chosen" has "$t" ' +check box "Heimdall" - Watches your computer for attacks actions=click'
            check "$page: that they need the internet, once" [ "$(grep -cE ' +label "You.re offline\. Connect to the internet to install these now, or get them from Agora later\."' "$t")" = 1 ]
            ;;
        summary)
            check "$page: the heading says which rows are locked" has "$t" ' +label ".*you can.t change the rows marked “Locked”\."'
            check "$page: no box to tick" lacks "$t" ' +check box "I understand'
            check "$page: Install does not wait" lacks "$t" ' +button "Install" .*\[disabled\]'
            check "$page: no note on the battery" lacks "$t" ' +label "Your computer is running on battery power\..*"'
            ;;
        summary-battery)
            check "$page: the note to plug in the charger" has "$t" ' +label "Your computer is running on battery power\. Plug in the charger .*"'
            check "$page: Install does not wait on it" has "$t" ' +button "Install" actions=click'
            ;;
        summary-beside)
            check "$page: the disk's row says beside Windows" has "$t" ' +label "Sample NVMe 1TB, 932 GB, alongside Windows"'
            check "$page: what happens to the disk, first" \
                has "$t" ' +label "•  .* will use the 530 GB of free space\. Windows and your files stay as they are\."'
            ;;
        summary-beside-shrink)
            check "$page: Windows shrunk, first among the changes to the disk" has "$t" " +label \"•  The Windows C: drive goes from 925 GB to 600 GB, and .* gets 325 GB\\. Windows will check its disk the next time it starts\\.\""
            ;;
        summary-started)
            check "$page: what the install is doing, beside Install" has "$t" ' +label "Copying the system \(5 of 10\)"'
            check "$page: Install does not wait on it" has "$t" ' +button "Install" actions=click'
            ;;
        installing)
            check "$page: the progress, named" has "$t" ' +progress bar "Installing"( .*)?'
            check "$page: the step under way" has "$t" ' +label "Setting up your account and apps \(8 of 10\)"'
            check "$page: what it is doing in it" has "$t" ' +label "Downloading and installing Vivaldi"'
            check "$page: nothing to stop it with" lacks "$t" ' +button .*'
            ;;
        done)
            check "$page: the heading" has "$t" ' +label ".* is installed"'
            check "$page: Save the log" has "$t" ' +button "Save the log"( - .*)? actions=click'
            check "$page: Restart now" has "$t" ' +button "Restart now" actions=click'
            ;;
        failed)
            check "$page: that it stopped" has "$t" ' +label "Couldn.t install .*"'
            check "$page: why" has "$t" ' +label "Couldn.t copy the system: there isn.t enough free space on the disk\."( actions=.*)?'
            check "$page: and the program's own words" has "$t" ' +label "Details: unsquashfs said: .*"( actions=.*)?'
            check "$page: what became of the disk" has "$t" ' +label "The disk was already erased\. What was on it is gone.*"'
            check "$page: Save the log" has "$t" ' +button "Save the log"( - .*)? actions=click'
            check "$page: Back" has "$t" ' +button "Back" actions=click'
            ;;
        close)
            check "$page: the question, a dialog named after it" has "$t" ' +dialog "Stop installing\?"'
            check "$page: what stopping leaves, in it" has "$t" ' +label ".* copying the system \(step 5 of 10\)\. Stopping now leaves the disk half-written: .*"'
            check "$page: Keep installing" has "$t" ' +button "Keep installing" actions=click'
            check "$page: Stop and close" has "$t" ' +button "Stop and close" actions=click'
            ;;
        already-running)
            check "$page: what it is" has "$t" ' +label "The installer is already open"'
            check "$page: Show it" has "$t" ' +button "Show it" actions=click'
            check "$page: Close" has "$t" ' +button "Close" actions=click'
            # there is no first window here: a reader's click says so
            walk --press "Show it" 2>> "$W/walk.log"
            walk_until "$W/already-running2.tree" ' +label "Couldn.t bring it to the front\. .*"'
            check "$page: a reader's click on Show it says it was not found" \
                has "$W/already-running2.tree" ' +label "Couldn.t bring it to the front\. .*"'
            ;;
    esac
    if [ "$page" = disk ]; then
        # a reader's click chooses Erase the disk: checked, and Next no longer waits
        walk --press "Erase the disk" 2>> "$W/walk.log"
        walk_until "$W/disk2.tree" ' +radio button "Erase the disk" - .* \[checked\] actions=click'
        check "$page: a reader's click chooses Erase the disk, and it says so" has "$W/disk2.tree" ' +radio button "Erase the disk" - .* \[checked\] actions=click'
        check "$page: Next goes on then" has "$W/disk2.tree" ' +button "Next" actions=click'
    fi
    check "$page: the installer is still running" running
    # the tree of the first page with a failure, to see why
    [ "$fails" = 0 ] || [ -n "$shown_tree" ] || { shown_tree=1; echo "The tree of --demo $page (the first 60 lines):"; head -60 "$t"; }
    done_with
done
[ -s "$W/walk.log" ] && tail -5 "$W/walk.log"
[ "$fails" = 0 ] && { echo "installer_a11y.sh: passed"; exit 0; }
echo "installer_a11y.sh: $fails failed"
exit 1

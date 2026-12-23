#!/bin/bash
# What our packages put into /etc/xdg/autostart starts by itself only in Yggdrasil's session (YGG-572): a computer can have a
# second desktop, and our panel, lock screen and password box have no business in that one. The lines of each recipe that install
# such an entry are run on a made-up root, every entry has to say OnlyShowIn=Yggdrasil, and systemd, which starts the folder's
# entries, is asked for which desktops it would.
#
#   tests/pkgbuilds/autostart_entries.sh        exit 0 passed, 1 failed
set -u
packages=$(cd "$(dirname "$0")/../../packages/pkgbuilds" && pwd)
generator=/usr/lib/systemd/user-generators/systemd-xdg-autostart-generator
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
fails=0
fail() {
    echo "FAIL  $*"
    fails=$((fails + 1))
}

# The commands of RECIPE that name the autostart folder, each with the text it installs when that stands in the recipe.
commands() {
    awk '!text && /\/etc\/xdg\/autostart\// { print; text = /<</; next } text { print; text = $0 != "EOT" }' "$1"
}

entries="$W/etc/xdg/autostart"
wanted=0
for recipe in "$packages"/*/PKGBUILD; do
    names=$(commands "$recipe" | grep -o '/etc/xdg/autostart/[^"]*\.desktop' | sort -u)
    [ -n "$names" ] || continue
    wanted=$((wanted + $(wc -l <<< "$names")))
    (
        # shellcheck disable=SC2034  # the recipe reads them
        startdir=$(dirname "$recipe") pkgdir=$W
        # shellcheck source=/dev/null
        source "$recipe"
        eval "$(commands "$recipe")"
    ) || fail "$recipe: its commands do not run"
done
found=$(find "$entries" -name '*.desktop' | wc -l)
[ "$found" -gt 0 ] && [ "$found" -eq "$wanted" ] || fail "$wanted entries are named in the recipes, $found were installed"

for entry in "$entries"/*.desktop; do
    grep -qx 'OnlyShowIn=Yggdrasil;' "$entry" || fail "$(basename "$entry") starts in every desktop: it does not say OnlyShowIn=Yggdrasil;"
    # (the generator makes no unit for a program that is not installed)
    sed -i 's|^Exec=.*|Exec=/usr/bin/true|' "$entry"
done

if [ -x "$generator" ]; then
    mkdir -p "$W/home" "$W/normal" "$W/early" "$W/late"
    env -i HOME="$W/home" XDG_CONFIG_DIRS="$W/etc/xdg" "$generator" "$W/normal" "$W/early" "$W/late" || fail "$generator: $?"
    units=$(find "$W/late" -maxdepth 1 -name 'app-*@autostart.service')
    [ "$(wc -l <<< "$units")" -eq "$found" ] || fail "systemd makes other units of the $found entries: $units"
    while read -r unit; do
        condition=$(sed -n 's/^ExecCondition=//p' "$unit")
        # (packages/session names its own session so)
        XDG_CURRENT_DESKTOP=Yggdrasil-Compositor:Yggdrasil sh -c "$condition" 2> /dev/null || fail "$(basename "$unit") does not start in Yggdrasil"
        for other in KDE GNOME Hyprland; do
            ! XDG_CURRENT_DESKTOP=$other sh -c "$condition" 2> /dev/null || fail "$(basename "$unit") starts in $other"
        done
    done <<< "$units"
elif [ -n "${YGGDRASIL_TEST_SYSTEMD_REQUIRED:-}" ]; then
    fail "$generator is not installed"
else
    echo "skipped: no systemd here ($generator)"
fi

[ "$fails" -eq 0 ] && echo "ok    $found autostart entries start in Yggdrasil's session only"
exit $((fails > 0))

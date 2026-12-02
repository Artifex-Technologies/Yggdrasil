#!/bin/bash
# The yggdrasil-compositor package's install note (packages/pkgbuilds/yggdrasil-compositor/yggdrasil-compositor.install, YGG-189):
# on a made-up root, it names the Yggdrasil builds left in /usr/local and says nothing when there are none.
#
#   tests/pkgbuilds/compositor_install.sh        exit 0 passed, 1 failed
set -u
here=$(cd "$(dirname "$0")" && pwd)
install_file="$here/../../packages/pkgbuilds/yggdrasil-compositor/yggdrasil-compositor.install"
W=$(mktemp -d)
trap 'rm -rf "$W"' EXIT
# shellcheck source=SCRIPTDIR/../../packages/pkgbuilds/yggdrasil-compositor/yggdrasil-compositor.install
note() { (source "$install_file" && _say_local_copies "$W/root"); }
fails=0
check() { # check WHAT COMMAND...
    local what=$1
    shift
    if "$@"; then echo "ok    $what"; else echo "FAIL  $what"; fails=$((fails + 1)); fi
}

mkdir -p "$W/root/usr/local/bin" "$W/root/usr/bin"
check "nothing said when /usr/local has no Yggdrasil build" [ -z "$(note)" ]

mkdir -p "$W/root/usr/local/lib/yggdrasil-own"
touch "$W/root/usr/local/lib/yggdrasil-own/yggdrasil-compositor"
ln -s ../lib/yggdrasil-own/yggdrasil-compositor "$W/root/usr/local/bin/yggdrasil-compositor"
ln -s /nowhere "$W/root/usr/local/bin/yggdrasil-compositor-session"
out=$(note)
echo "$out"
check "the compositor's link is named" grep -qx '     /usr/local/bin/yggdrasil-compositor' <<< "$out"
check "a dangling link is named too" grep -qx '     /usr/local/bin/yggdrasil-compositor-session' <<< "$out"
check "the folder of builds is named" grep -qx '     /usr/local/lib/yggdrasil-own' <<< "$out"
check "the way to remove them names them all" \
    grep -qxF '   sudo rm -r /usr/local/bin/yggdrasil-compositor /usr/local/bin/yggdrasil-compositor-session /usr/local/lib/yggdrasil-own' <<< "$out"
check "nothing was removed" [ -L "$W/root/usr/local/bin/yggdrasil-compositor" ]
check "post_install and post_upgrade say it" [ "$(grep -c '^  _say_local_copies$' "$install_file")" = 2 ]
[ "$fails" = 0 ] && { echo "compositor_install.sh: passed"; exit 0; }
echo "compositor_install.sh: $fails failed"
exit 1

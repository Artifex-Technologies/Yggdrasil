#!/bin/sh
# sandbox.sh WORLD COMMAND...: for the tests that need root's folders. Started inside `unshare -rm` (a user and mount
# namespace of its own, gone with the process tree): WORLD/run as /run with WORLD/agora as /run/user/1000/agora, and
# WORLD/cache as pacman's /var/cache/pacman/pkg, so nothing of the real ones is seen or touched.
w=$1
shift
mkdir -p "$w/run/user/1000/agora" /var/cache/pacman/pkg || exit 99
mount --bind "$w/run" /run || exit 99
mount --bind "$w/agora" /run/user/1000/agora || exit 99
mount --bind "$w/cache" /var/cache/pacman/pkg || exit 99
exec "$@"

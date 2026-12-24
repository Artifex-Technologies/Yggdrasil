#!/bin/bash
# real-systemd.sh PKG-ROOT: the built pkg-root and its unit under a real systemd, in a container (rootless podman, no network,
# the image docker.io/library/archlinux:base). By hand, not in CI; about five minutes. pacman is a made-up one that prints like
# the real one, takes a minute, and takes signals as it does. What is shown:
#   - as it was before (no unit to start): the end of the asker's control group is pacman's end, in the middle of the packages
#   - the asker's control group killed: pacman goes on to its end, which is written down; a cancel reaches it all the same
#   - `systemctl daemon-reexec` and `daemon-reload` in the middle are no end, for the asker neither
#   - the unit stopped: before the first change pacman is stopped, after it the stop waits. `systemctl isolate` does not stop it
#   - `systemctl poweroff` in the middle: pacman comes to its last line, with the network and /boot still there
# In braces, so that bash reads it whole first: an edit while it runs would make bash go on in the middle of a line, here.
{
set -u
here=$(cd "$(dirname "$0")" && pwd)
bin=$(realpath "${1:?usage: real-systemd.sh PKG-ROOT}")
box=agora-real-systemd-$$
dir=$(mktemp -d)
bad=0
trap 'podman rm -f -t 0 "$box" > /dev/null 2>&1; rm -rf "$dir"' EXIT

in_box() { podman exec "$box" "$@"; }
check() { # check WORDS COMMAND...
  local words=$1; shift
  if "$@"; then echo "  ok: $words"; else echo "  FAILED: $words"; bad=1; fi
}
# waits until COMMAND holds, SECONDS at most
until_true() { local n=$(($1 * 5)); shift; while ! "$@"; do n=$((n - 1)); [ $n -gt 0 ] || return 1; sleep 0.2; done; }

cat > "$dir/pacman" <<'P'
#!/bin/bash
[ "$1" = -Qq ] && exec cat /srv/installed
lock=/var/lib/pacman/db.lck begun='' stop=''
say() { printf '%s\n' "$@"; printf '%s\n' "$@" >> /volume/pacman.log; }
[ -e $lock ] && { echo 'error: failed to init transaction (unable to lock database)' >&2; exit 1; }
touch $lock
# as the real one: SIGINT and SIGHUP end it before the changes, and after the package at hand among them, and it lets go of its lock.
# SIGTERM kills it, and the lock stays
trap 'if [ "$begun" ]; then stop=1; else rm -f $lock; say "" "Interrupt signal received"; exit 130; fi' INT HUP
if [ "$1" = -Rns ]; then
  say 'checking dependencies...' ':: Running pre-transaction hooks...' ':: Processing package changes...' "removing ${*:3}..."
  grep -vxF "$(printf '%s\n' "${@:3}")" /srv/installed > /srv/left; cp /srv/left /srv/installed
  rm -f $lock; exit 0
fi
say ':: Synchronizing package databases...' ' core downloading...' ':: Starting full system upgrade...' 'resolving dependencies...' \
  'looking for conflicting packages...' '' 'Packages (20) linux-7.3.8-1' '' ':: Proceed with installation? [Y/n] ' ':: Retrieving packages...'
for i in 1 2 3 4 5; do sleep 2; say " package$i-1-1-any downloading..."; done
say 'checking keyring...' 'checking package integrity...' 'loading package files...' 'checking for file conflicts...' \
  ':: Running pre-transaction hooks...' '(1/1) Removing linux initcpios...'
begun=1
sleep 2
say ':: Processing package changes...'
for i in $(seq 20); do
  say "installing package$i..."; sleep 2
  echo "package$i" >> /srv/installed
  [ "$stop" ] && { rm -f $lock; exit 0; }
done
say ':: Running post-transaction hooks...' '(1/2) Updating linux initcpios...'; sleep 6
mountpoint -q /boot && boot=mounted || boot=gone
say "(2/2) The kernel is in place (/boot is $boot, the network is $(systemctl is-active network.target))"
rm -f $lock
P
chmod 755 "$dir/pacman"
# a /boot that is mounted when it can be: such a one is no part of local-fs.target
printf '[Mount]\nWhat=tmpfs\nWhere=/boot\nType=tmpfs\n' > "$dir/boot.mount"
mkdir "$dir/volume"

# SYS_ADMIN is over the container's own folders only: systemd mounts /boot with it
podman run -d --systemd=always --cap-add SYS_ADMIN --network none --pids-limit 2000 -v "$dir/volume:/volume" --name "$box" \
  docker.io/library/archlinux:base /usr/lib/systemd/systemd > /dev/null || exit 1
until_true 30 in_box test -S /run/systemd/private || exit 1
in_box mkdir -p /usr/lib/agora /run/user/1000/agora
podman cp "$bin" "$box:/usr/lib/agora/pkg-root"
podman cp "$here/../data/yggdrasil-agora-packages@.service" "$box:/usr/lib/systemd/system/"
podman cp "$dir/pacman" "$box:/usr/bin/pacman"
podman cp "$dir/boot.mount" "$box:/etc/systemd/system/boot.mount"
in_box systemctl daemon-reload
in_box systemctl start boot.mount || exit 1
in_box systemctl --version | head -1

# pkg-root as pkexec starts it, in the control group of a unit that stands for the person's session
session() {
  in_box sh -c 'rm -f /run/user/1000/agora/x.cancel /tmp/out /tmp/code; echo base > /srv/installed; : > /volume/pacman.log'
  in_box systemd-run -q --unit=session --collect -E PKEXEC_UID=1000 sh -c \
    '/usr/lib/agora/pkg-root /run/user/1000/agora/x.cancel "$@" > /tmp/out 2>&1; echo $? > /tmp/code' sh "$@"
}
end_session() { in_box systemctl kill --signal=KILL session.service; }
said() { grep -qF -- "$1" "$dir/volume/pacman.log"; }
last() { tail -n 1 "$dir/volume/pacman.log"; }
newest() { in_box sh -c 'ls /run/agora/*.json 2>/dev/null | tail -n 1'; }
ended() { in_box sh -c "grep -q '\"code\": $1,' $(newest)" 2> /dev/null; }
running() { in_box pgrep -x pacman > /dev/null; }
unit() { local id; id=$(basename "$(newest)" .json); echo "yggdrasil-agora-packages@$id.service"; }
nothing_loaded() { [ -z "$(in_box systemctl list-units --all --plain --no-legend '*agora*')" ]; }
no_lock() { ! in_box test -e /var/lib/pacman/db.lck; }
done_line='(2/2) The kernel is in place (/boot is mounted, the network is active)'
came_to_its_end() { [ "$(last)" = "$done_line" ]; }

echo "As it was before: systemd does not start the unit, and the session is killed in the middle"
in_box systemctl mask --runtime -q "yggdrasil-agora-packages@.service"
session pacman -Syu --noconfirm
check "pacman runs all the same" until_true 30 said "installing package2..."
end_session; sleep 3
check "it was killed with the session, at: $(last)" eval '! running'
in_box systemctl unmask --runtime -q "yggdrasil-agora-packages@.service"
in_box rm -f /var/lib/pacman/db.lck

echo "The session is killed in the middle"
session pacman -Syu --noconfirm
until_true 30 said "installing package2..."
end_session; sleep 3
check "pkg-root is gone, pacman is not" eval '! in_box test -e /tmp/code && running'
check "systemd says that the unit is active" in_box systemctl is-active -q "$(unit)"
check "pacman came to its end" until_true 90 came_to_its_end
check "which is written down with its code, 0" until_true 5 ended 0
check "nothing of it stays loaded" until_true 5 nothing_loaded

echo "systemd starts itself anew and reads its units again in the middle, and the asker is still there"
session pacman -Syu --noconfirm
until_true 30 said "installing package2..."
in_box systemctl daemon-reexec; sleep 2
in_box systemctl daemon-reload
check "nobody took that for the end" eval 'sleep 3; running && ! in_box test -e /tmp/code && ! ended 0'
check "pacman came to its end" until_true 90 came_to_its_end
check "the asker has its code, 0" until_true 5 in_box grep -qx 0 /tmp/code
check "and all that it printed" eval 'in_box cat /tmp/out | cmp -s - "$dir/volume/pacman.log"'
check "nothing of it stays loaded" until_true 5 nothing_loaded

echo "The session is killed, then the install is cancelled"
session pacman -S --noconfirm app
until_true 30 said "installing package3..."
end_session; sleep 1
in_box touch /run/user/1000/agora/x.cancel
check "the end is a cancel's, 130" until_true 20 ended 130
check "what it had installed is gone again" eval '[ "$(in_box cat /srv/installed)" = base ]'
check "pacman's lock is not left behind" no_lock

echo "The unit is stopped before the first change, which \`systemctl isolate\` does not do"
session pacman -Syu --noconfirm
until_true 30 said "package2-1-1-any downloading..."
in_box systemctl isolate multi-user.target
check "that ended pkg-root, and pacman goes on" eval '! in_box test -e /tmp/code && running'
SECONDS=0; in_box systemctl stop "$(unit)"
check "the stop took $SECONDS s, and the end is a cancel's, 130" ended 130
check "nothing was changed" eval '! said "Running pre-transaction hooks"'
check "pacman's lock is not left behind" no_lock

echo "The unit is stopped after the first change"
session pacman -Syu --noconfirm
until_true 30 said "Removing linux initcpios"
SECONDS=0; in_box systemctl stop "$(unit)"
check "the stop took $SECONDS s: pacman came to its end" came_to_its_end
check "which is written down with its code, 0" ended 0

echo "The computer is shut down in the middle"
session pacman -Syu --noconfirm
until_true 30 said "installing package2..."
SECONDS=0; in_box systemctl poweroff
podman wait "$box" > /dev/null
check "it was off after $SECONDS s: pacman came to its end" came_to_its_end
echo "  pacman's last line: $(last)"

[ $bad = 0 ] && echo "All as it should be." || echo "Not all is as it should be."
exit $bad
}

#!/usr/bin/env bash
# The compositor's headless tests with Yggdrasil's own programs (tests/apps.rs), the protocol tests (tests/behaviour.rs), the
# session lock (tests/lock.rs), the tools' layer (tests/tools.rs), the session's shortcut table (tests/keys.rs), its window look
# (tests/look.rs), the system's keyboard layout and the screens' settings (tests/outputs.rs), window places and tiling screens
# (tests/places.rs), the window list and window pictures (tests/capture.rs), the pointer (tests/pointer.rs), Settings >
# Peripherals' input.conf (tests/input.rs), a restart or sleep that something holds (tests/hold.rs) and files dragged into and out
# of Minos and Settings (tests/dnd.rs, its `programs` only), run in a rootless podman container: no devices (no GPU, no input), no
# network, no system bus, nothing of the running desktop. The way to run them on a desktop machine; CI runs the same tests in its
# own container (the compositor-headless job).
#
#   packages/compositor/tests/apps-podman.sh [cargo test filters...]
#
# Builds what it needs first (debug): the compositor and its tests, the panel, Settings, Minos, yggdrasil-snap, yggdrasil-close and
# yggdrasil-logout (packages/wm), yggdrasil-idle, yggdrasil-polkit, and the lock screen with --features test-auth in a folder of its own
# (target/test-auth), so the normal build of the lock is never the test one, and with it the screensaver and the login screen;
# and ygg-theme and ygg-cursors (packages/theme), which draws Yggdrasil's cursor theme into target/test-cursors for the pointer test.
# YGGDRASIL_TEST_SHOTS=FOLDER keeps the panel's screenshots there to look at.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../../.." && pwd)
target=$repo/target
unset CARGO_TARGET_DIR # the container is given the checkout's own target folder
image=localhost/yggdrasil-headless-test
# what the programs load and the tests start, as in CI's compositor-headless job without what only builds there. libinput and
# seatd (libseat): the compositor links them for its hardware backend and does not start without them, headless neither
packages="pixman wayland libxkbcommon libinput seatd fontconfig ttf-dejavu dbus libnotify mesa libglvnd grim"

command -v podman >/dev/null || { echo "apps-podman: podman is not installed" >&2; exit 2; }

(cd "$repo/packages/panel" && cargo build --locked)
(cd "$repo/packages/settings" && cargo build --locked)
(cd "$repo/packages/minos" && cargo build --locked)
(cd "$repo/packages/wm" && cargo build --locked)
(cd "$repo/packages/idle" && cargo build --locked)
(cd "$repo/packages/polkit" && cargo build --locked)
(cd "$repo/packages/colorpicker" && cargo build --locked)
(cd "$repo/packages/lock" && cargo build --locked --features test-auth --target-dir "$target/test-auth" --bin yggdrasil-lock --bin yggdrasil-splash --bin yggdrasil-greeter --bin yggdrasil-shot)
(cd "$repo/packages/theme" && cargo build --locked --bin ygg-cursors --bin ygg-theme)
[ -f "$target/test-cursors/Yggdrasil/cursors/default" ] || "$target/debug/ygg-cursors" "$target/test-cursors/Yggdrasil" >/dev/null
cd "$repo/packages/compositor"
cargo build --locked
tests=$(cargo test --locked --no-run --test apps --test behaviour --test lock --test tools --test keys --test look --test outputs --test places \
        --test capture --test pointer --test input --test hold --test dnd --message-format=json 2>/dev/null |
    grep -E '"profile":\{[^}]*"test":true' | grep -o '"executable":"[^"]*"' | sed 's/"executable":"//; s/"$//')
[ -n "$tests" ] || { echo "apps-podman: the test programs were not built" >&2; exit 2; }

# the image is labelled with the packages it was made with: one made for another list is made again
current() { [ "$(podman image inspect --format '{{index .Labels "packages"}}' "$image" 2>/dev/null)" = "$packages" ]; }
if ! current; then
    echo "apps-podman: making the container image $image (Arch with the libraries the programs load, about 1 GB) ..."
    podman rm -f ygg-headless-test-build >/dev/null 2>&1 || true
    podman image rm "$image" >/dev/null 2>&1 || true
    podman run --name ygg-headless-test-build docker.io/library/archlinux:base \
        sh -c "pacman -Syu --noconfirm --needed $packages >/dev/null && useradd -m ci" &&
        podman commit --change "LABEL packages=\"$packages\"" ygg-headless-test-build "$image" >/dev/null
    podman rm -f ygg-headless-test-build >/dev/null 2>&1 || true
    current || { echo "apps-podman: could not make the container image" >&2; exit 2; }
fi

shots=()
if [ -n "${YGGDRASIL_TEST_SHOTS:-}" ]; then
    mkdir -p "$YGGDRASIL_TEST_SHOTS"
    # the container's test user is another user id on this machine: it may write there
    chmod 0777 "$YGGDRASIL_TEST_SHOTS"
    shots=(-v "$YGGDRASIL_TEST_SHOTS:/shots" -e YGGDRASIL_TEST_SHOTS=/shots)
fi

status=0
mkdir -p "$target/tmp" # the container cannot make the place its own is mounted on: the checkout is there to read only
for t in $tests; do
    rel=${t#"$target"/}
    echo "apps-podman: $(basename "$t")"
    only=()
    case $(basename "$t") in dnd-*) [ $# -gt 0 ] || only=(programs::) ;; esac
    # the checkout where it was built, to read: the panel's fixture (tests/screenshots) is found from there; and Cargo's folder
    # for test files, target/tmp, empty and the container's own, for what the tests write
    podman run --rm --network=none --user ci -v "$target:/target:ro" -v "$repo:$repo:ro" --tmpfs "$target/tmp:notmpcopyup" \
        -e YGGDRASIL_COMPOSITOR=/target/debug/yggdrasil-compositor \
        -e YGGDRASIL_TEST_PANEL=/target/debug/yggdrasil-panel \
        -e YGGDRASIL_TEST_SETTINGS=/target/debug/yggdrasil-settings \
        -e YGGDRASIL_TEST_MINOS=/target/debug/minos \
        -e YGGDRASIL_TEST_LOCK=/target/test-auth/debug/yggdrasil-lock \
        -e YGGDRASIL_TEST_SPLASH=/target/test-auth/debug/yggdrasil-splash \
        -e YGGDRASIL_TEST_SHOT_TOOL=/target/test-auth/debug/yggdrasil-shot \
        -e YGGDRASIL_TEST_GREETER=/target/test-auth/debug/yggdrasil-greeter \
        -e YGGDRASIL_TEST_COLORPICKER=/target/debug/yggdrasil-colorpicker \
        -e YGGDRASIL_TEST_SNAP=/target/debug/yggdrasil-snap \
        -e YGGDRASIL_TEST_CLOSE=/target/debug/yggdrasil-close \
        -e YGGDRASIL_TEST_LOGOUT=/target/debug/yggdrasil-logout \
        -e YGGDRASIL_TEST_IDLE=/target/debug/yggdrasil-idle \
        -e YGGDRASIL_TEST_POLKIT=/target/debug/yggdrasil-polkit \
        -e YGGDRASIL_TEST_CURSORS=/target/test-cursors \
        -e YGGDRASIL_TEST_THEME=/target/debug/ygg-theme \
        -e YGGDRASIL_TEST_APPS_REQUIRED=1 "${shots[@]}" \
        "$image" "/target/$rel" --test-threads=2 "${only[@]}" "$@" || status=1
done
exit $status

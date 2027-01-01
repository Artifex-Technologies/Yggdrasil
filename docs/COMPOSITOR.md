# yggdrasil-compositor

Yggdrasil's own Wayland compositor (Rust, on [Smithay](https://github.com/Smithay/smithay)): the piece that would let the screen
lock, the idle manager, the panel and the login screen all run on one compositor that Yggdrasil controls. Source: `packages/compositor`.

Yggdrasil's desktop runs on this compositor and on no other. The login entry "Yggdrasil" starts
`yggdrasil-compositor-session` (Rust, `packages/session/src/own_session.rs`), which starts the compositor on the hardware
(`--drm`) with the session's autostart as its first program. The session also gives game stats (MangoHud, for a game
started with `MANGOHUD=1`) Yggdrasil's look: one slim line across the top centre in the accent colour and the desktop's
font, written to `$XDG_RUNTIME_DIR/yggdrasil-mangohud.conf` at sign-in and named in `MANGOHUD_CONFIGFILE`
(`packages/session/src/gamestats.rs`); a `~/.config/MangoHud/MangoHud.conf` of my own, or a file I name myself, wins. When an
update of the compositor does not start, the login screen's Safe Mode entries start the desktop that last worked
([SAFE_MODE.md](SAFE_MODE.md)). The compositor also runs nested in a window (below), headless, with no screen at all, for
tests (next section), and on the screen of a virtual machine. Our own desktop pieces are tested on it in CI, headless.

## The hardware backend

    yggdrasil-compositor --drm [--run COMMAND ...]

Started from a text console, it drives the screens itself (`src/udev.rs`): libseat (logind or seatd), udev for the GPUs and
their connectors, OpenGL ES on GBM/EGL where the GPU has hardware 3D and pixman on dumb buffers where it has not, a Smithay
`DrmCompositor` per screen with frames paced by the page flip (and none drawn while nothing changes), libinput, Ctrl+Alt+Fn to
other virtual terminals and back, and a clean exit (`ctl quit` or a signal) that gives the console back. The control socket
moved to `src/control.rs` so both backends serve Yggdrasil's tools; the headless test commands stay headless-only.

Checked in a virtual machine of my own (`packages/compositor/tests/drm-vm.sh`: an Arch guest under plain QEMU as my user, on
Limbo's Arch cloud image, with a virtio GPU with and without virgl, a USB keyboard and tablet; Limbo's own guests have no display
and need root): the panel's bar, notch and dock and Settings drawn on the virtual screen, Settings > Displays naming the screen
from its EDID ("RHT QEMU Monitor (Virtual-1)", 1920x1080 at 75 Hz), a mode change from wlr-randr reaching the CRTC, foot typed
into and clicked through libinput, Ctrl+Alt+F2/F3/F4 and back with logind and with seatd, with OpenGL ES and with pixman, and
the console back after `ctl quit` and after SIGTERM. At rest it takes about
a millisecond of processor time in 60 s. Every number and what is
left: [packages/compositor/README.md](../packages/compositor/README.md#the-hardware-backend).

What the VM taught: logind lets a session switch terminals only through polkit (`org.freedesktop.login1.chvt`, allowed for the
active session): without polkit the switch is refused; Labyrinth has polkit. QEMU's `screendump` has no surface for a virgl
picture under egl-headless; its VNC server reads it back, so the test machine takes screenshots through VNC.

Three things the first run found, fixed the same day: Settings drew a new picture every few seconds while idle (it now wakes
only for a change: docs/APPS_SETTINGS.md); the programs the compositor starts inherited SIGTERM, SIGINT and SIGHUP blocked from
its signalfd, so Settings never ended on SIGTERM (they are unblocked for them now, and Settings closes on them itself); and a
screen switched to a smaller mode left Settings partly off it (floating windows are now pulled back inside the free room of
their screen when its mode or scale changes or it goes, on the headless and hardware backends alike: `placement::inside`,
`tests/behaviour.rs`).

## The hardware backend on a laptop

What a laptop needs, for my ThinkPad X1 Yoga (Intel Iris Xe): the internal screen known by its connector (eDP, LVDS, DSI) and
given a CRTC first; the lid (closed with a monitor on: the panel leaves its CRTC as if unplugged; alone: dark, for logind to
suspend); the tablet-mode switch recorded; hotplug with CRTCs given back and docks' new MST connectors; a default scale from the
screen's size (1.25 for the laptop's 14-inch 1920x1200 panel, what I had chosen for it by hand); waking from a suspend told by the kernel
(a timer cancelled on resume: no D-Bus) and every screen set up again; screens off as a CRTC switched off; the touchpad's and
TrackPoint's settings from input.conf; the touchscreen as wl_touch and the pen as tablet-v2 to a program that takes it (pressure,
tilt, the eraser end), else as a pointer; and screen copies drawn again on the GPU (grim, the panel's previews). The rules have unit
tests and the touchscreen and the pen headless tests; the rest is tried by hand on
the laptop's text console with `packages/compositor/tests/laptop-tty.sh`. What each part does and whether it has been checked:
[packages/compositor/README.md](../packages/compositor/README.md#the-laptop).

## The hardware backend on a machine nobody set up

Nobody edits monitors.lua on a new machine, so the defaults have to be right on a machine nobody set up, and one switch should tell a
driver's fault from mine. A screen no rule names now runs at its own size at the fastest rate it has for it (an ultrawide
came up at the 60 Hz its EDID names first), and at its own mode when the GPU refuses that one at the first modeset; a mode the GPU refuses, then or later from Settings, leaves the screen at the mode it has for programs and
Settings too, so nothing shows a rate the screen is not running. `highrr` and `highres` stay at the screen's own shape, so a
cinema 4096x2160 or a monitor's 800x600 at 60.32 Hz is never chosen. The GL context is asked for at high priority, with the
default as the fallback, and each GPU's line says what EGL granted. `YGGDRASIL_COMPOSITOR_CURSOR_PLANE=0` draws the pointer
into each frame instead of on a cursor plane. A laptop's or handheld's panel mounted turned in its case starts upright from its
'panel orientation' unless monitors.lua gives it a turn (Settings writes `transform = 0` once no turn was chosen there, so
that choice lasts); where the session runs the tablet watcher (a machine with an accelerometer or a tablet-mode switch), the
watcher's turn, counted from a panel that sits upright, replaces it a moment later. When the compositor
ends, the Night Light tint is taken off the CRTCs before the GPUs are let go, so the next session is not tinted; the same
before Ctrl+Alt+Fn shows another terminal, and the tint goes back on when the compositor's terminal shows again. The GPU
priority, the cursor plane switch, the panel orientation and the tint at the end are ideas from reading Valve's gamescope (no
code taken). Unit tests cover the rules, the mode choice with two real monitors' mode lists; none of
it has run on hardware yet. Each part and its check:
[packages/compositor/README.md](../packages/compositor/README.md#on-a-machine-nobody-set-up).

## Headless: the hidden test mode

    yggdrasil-compositor --headless [--outputs N] [--size WxH] [--scale S] [--output WxH[@S[@HZ]]]... [--run COMMAND ...]

(`--backend headless` is the same.) No window, no screen, no GPU and no input devices: each output is a picture in memory, drawn with
Smithay's software renderer (pixman), so it runs in a CI container. Source: `src/headless.rs`.
`YGGDRASIL_COMPOSITOR_RENDERER=gles` draws the screens with OpenGL ES on Mesa's software device instead (still no GPU), each
changed frame read back into its picture: the hardware backend's way of drawing, for the colour filters' shader (below).
- **Outputs**: `--outputs 2 --size 1600x900 --scale 1.5` gives two alike, `--output 1600x900 --output 1280x720@1.5` one of each;
  default one 1920x1080 at scale 1. They are named HEADLESS-1, HEADLESS-2 ... and sit side by side from 0,0. Each is a wl_output
  (version 4, with its name) and an xdg-output with its logical size and place.
- **Scale**: programs are told it through wp-fractional-scale (in 120ths), wl_surface's preferred buffer scale (version 6) and
  wl_output's whole-number scale (1.5 is sent as 2 there); the panels' first configure already carries it, and everything is drawn
  at the output's scale (a 1.5 output shows the panel sharp, not blown up).
- **Several outputs** (this needed changes beyond the backend): each output has its own panels (layer map), its own lock surface
  while locked, its own part of the scene, and the pointer finds the output it is on. The profile question shows on the first output, the
  window switcher on the screen of the window with the keyboard; windows open, maximize and go full screen there.
- **Control socket** in the compositor's own runtime folder (`$XDG_RUNTIME_DIR/yggdrasil-compositor-wayland-N.ctl`, mode 0600,
  printed as `YGGDRASIL_COMPOSITOR_CTL=...`), one line per connection; `yggdrasil-compositor ctl COMMAND` sends one:
  `outputs`, `resize HEADLESS-1 1280x720`, `scale HEADLESS-1 1.5`, `screenshot HEADLESS-1 /path/shot.png` (what is pending is drawn
  first), `windows`, `layers`, `quit`. The answer is the lines, then `ok` or `error: ...`.
- **Safety**: it refuses to start without `XDG_RUNTIME_DIR`, and refuses the desktop's own `/run/user/UID` unless
  `YGGDRASIL_COMPOSITOR_SHARED_RUNTIME=1`; WAYLAND_DISPLAY, DISPLAY and other compositors' variables are cleared before
  anything starts, so nothing it starts can reach the running desktop. XWayland is left out unless
  `YGGDRASIL_COMPOSITOR_XWAYLAND=1`. A socket path must fit in 108 bytes, so give it a short folder (the tests use `/tmp`).
- **Lightness**: as nested, nothing is drawn while nothing changes; a burst of commits is folded into at most one frame per 16 ms.
- **The panel runs on it**: the wallpaper, the top bar and the dock map and draw (wlr-layer-shell, xdg-output, wlr-foreign-toplevel,
  fractional scale, viewporter, cursor-shape are the same code as nested), at scale 1 and 1.5, and follow a size change. Its window
  previews come through ext-foreign-toplevel-list and ext-image-copy-capture (below).

Tests (`cargo test` in `packages/compositor`; the CI's rust job runs them): 30 in all, 24 unit tests (5 new: the options, sizes
and scales, the refused runtime folder) and 6 end-to-end ones in `tests/headless.rs`, where a small Wayland client of the test's own
talks to a compositor started in a private folder: the outputs appear with the size, scale, name and place asked for (one and
several); a layer surface (a red bar) and a toplevel (a blue window) are mapped and listed, and the screenshot shows red and blue
exactly where they were put and the background elsewhere; a resize and a scale change reach the client (output events, a new
configure, the fractional scale 120 -> 240 -> 150); a bar drawn at buffer scale 2 on a scale 2 output covers exactly its rows of
the picture; `quit` ends it and leaves no socket behind; no runtime folder is refused.

**The panel's leak test runs on it** (`packages/panel/tests/leak-stress.sh --compositor yggdrasil`, CI job
`panel-leaks-own-compositor`; the sway variant and its job stay until this one has proven itself): the same notifications, pop-ups
and resizes, counting the panel's memfd mappings in this compositor's `/proc/PID/smaps` (Smithay keeps a shared-memory pool mapped
while a buffer made from it lives, as wlroots does). Proof, 20 rounds, 2026-11-10: the panel from main passes (9 mappings, 2.3 MB
after the warm-up and after 20 rounds); the leaky panel (the parent of c79d95f) fails (32 mappings after the warm-up, 376 after 20
rounds, about 490 MB). The same in the rootless podman container (`--podman`): main 9 mappings, pass; leaky 374, fail. For
comparison headless sway in that container: main 12, pass; leaky 617, fail.

**The panel with a finger** (`packages/panel/tests/touch.sh`, the same CI job): taps through the compositor's headless
`touch-down`/`touch-up` on the start button, the notch (tap and pull) and away from each popover; a long press on a dock app of
the test's own (pinned, never started) and a tap on its menu's Remove from dock; and with `TOUCH_APP` a long press on that
program's dock icon, then its window minimized and brought back through the menu's Show windows. It holds the laptop's touch bugs
fixed: a tap outside a popover closes it while the finger is down, the compositor sends no `up` for the gone surface, and the
panel had taken the finger as still down and ignored the next touch; a long press on a dock app minimized it as its window list
opened; and a long press listed the windows, so a finger had no way to the app's menu (YGG-147). Proof: the panel before the fix
fails "the next tap on the start button" and "a tap on the notch"; with it all pass (and the dock checks with the Calculator).
The panel before YGG-147 fails the three menu checks with no program running, and 6 of the 20 checks with the
Calculator; with it all pass.

**Yggdrasil's own programs are tested on it** (details, the full list of commands and tests, what the desktop does
on it and its known limitations: [packages/compositor/README.md](../packages/compositor/README.md)). The control
socket now also makes input inside the compositor (`key`, `type`, `pointer`, `click`: no input device is opened) and reports
`focus`, `workspace`, `lock`, `free` and every window with its workspace and states. Headless it offers wlr-screencopy (grim and
yggdrasil-shot work) and wlr-output-power (yggdrasil-idle's screens off). Windows now open centred in the room the bar and the dock
leave free and keep clear of them (`placement.rs`); a panel that asks for
the keyboard exclusively (the start menu) gets it at once and gives it back; a second locker is refused while the first runs, and a locker is told `locked` once every screen that is on has shown the lock ([LOCKSCREEN.md](LOCKSCREEN.md), Safety cases); the media keys' shortcuts work on the lock screen, no others.
`tests/behaviour.rs` (own small clients) and `tests/apps.rs` (the panel, Settings drawn in software, the lock screen's
test-auth build on two outputs) run in CI's `compositor-headless` job, and on a desktop through `tests/apps-podman.sh` in a
container with no devices and no network. One test there is for a program of another
repository, the Argus app (argus-app against its fake Flipper on a socket): skipped unless its programs are named, even in CI;
Argus's `argus-tools/crates/argus-app/smoke-yggdrasil.sh` names them and runs it in the same container.

Not built headless yet: GPU buffers (linux-dmabuf is not offered: shared memory only). Outputs added or removed while running and
placed other than side by side are built (below), and so are the window previews and the pointer:

**The dock's window previews and the pointer** (items 6 and 7 of the README's list; details in
[packages/compositor/README.md](../packages/compositor/README.md)). The panel takes pictures of windows through
ext-foreign-toplevel-list, ext-image-capture-source and ext-image-copy-capture, so the compositor offers them
(`src/capture.rs`; the list is Smithay's): each window drawn on its own at its screen's scale, covered, on another desktop or
minimized, never while the session is locked; the panel's card shows the window's picture on it (`tests/apps.rs`), and
`tests/capture.rs` checks the protocols with the tests' own client. The compositor draws the pointer (`src/pointer.rs`) with the
cursor theme as `ygg-theme cursor` stores and sets it (appearance.conf, the running compositor through yggdrasil-wm, XCURSOR_SIZE),
a program's own cursor surface and the shapes programs name, hides it while yggdrasil-idle has the screen dimmed (the pointer
timeout through yggdrasil-wm) and moves it onto a remaining screen when its screen goes; headless it is painted over the screen's
picture like a hardware cursor plane, so only `screenshot ... pointer`, grim -c and copies that ask for it show it
(`tests/pointer.rs`, with snapshots, Yggdrasil's own arrow among them). GPU buffers for the copies (dmabuf) come with the
hardware backend. The same day it took Settings > Peripherals' mouse and keyboard settings (`input.conf`, read with yggdrasil-wm's parser at
start and on reload, which Settings asks for through yggdrasil-wm once it has saved the file): key repeat for every program, Num Lock when the session starts (`numlock`: on, off or remember, with the keyboards' lights following the three locks; the lights go through libinput's LED call, so a keyboard that has none stays dark), and headless the virtual
mouse's speed, scrolling and left-handed buttons (`src/input.rs`, `tests/input.rs`). And no floating
window opens bigger than its screen: one bigger than the free room is made as big as it less the outer gap and centred
(`placement.rs`'s `open`), remembered places are put back no bigger than the screen is now, and a dialog of
the same process counts as the same program for them.

**Yggdrasil's own tools talk to it through yggdrasil-wm** (`packages/wm`, the layer they share): the panel's desktop
buttons, window zones, Snap Assist and the dock's minimize, `yggdrasil-snap`, `yggdrasil-close` and the idle manager's pointer find
the compositor by its control socket for their Wayland display.
The control socket got the desktop commands they use (`src/wmctl.rs`: windows with numbers of their own, desktops, screens, the
pointer, placing, maximizing, minimizing and closing windows); a window's title can no longer add lines to an answer. Proof in
the headless tests (`tests/tools.rs`, `tests/apps.rs`); details in [packages/compositor/README.md](../packages/compositor/README.md).
The rest of the desktop uses it too: the Task Manager, the clipboard's paste, `yggdrasil-logout`, Settings (Displays, reload, the
shortcuts list, focusing a pop-out), the game fixes, the pointer theme, the shortcuts card and config-error toast, the browser
warm-up, the portal, the screenshot tool and splash and the installer's keyboard try-out; the control socket gained the
commands for them (window processes, layers, bindings, reload, paste, the pointer theme, the keyboard layout, exit).

**Gestures on a touchpad** (`src/gestures.rs`, YGG-644): swipes, pinches and holds go to the program under the pointer when it asks for
them (`zwp_pointer_gestures_v1`). Three fingers up open the start menu and three down close it; with the switch in Settings > Mouse
off they are the program's too. What a gesture is for is settled when it begins, so no program sees half of one.

**The session's shortcut table and window look** (items 2 and 4 of the README's list; details and known limitations in
[packages/compositor/README.md](../packages/compositor/README.md)). The compositor's built-in table holds the desktop's shortcuts
([SHORTCUTS.md](SHORTCUTS.md) is generated from it, and a unit test fails when that file is stale), with their words and command
lines, taps on a modifier (Super for the start menu, Ctrl for Find my mouse) and repeat for held volume, brightness and magnifier
keys; Super+Shift+M shows the minimized windows. Windows get the desktop's look: the accent border, corners rounded at 10, the
shadow and the gaps, but for a maximized one, which goes from side to side with square corners and is as far from the bar's
pills and from the dock as the pills are from the screen's edge, and the open, close and move animations (800 ms, quick at first and
easing out), none with "reduce motion". `tests/keys.rs` (stand-ins on the compositor's PATH) and `tests/look.rs` (PNG snapshots, a stopped clock for the
frames in an animation) run in CI's `compositor-headless` job and in `tests/apps-podman.sh`.

**The system's keyboard, the screens' settings and window places** (items 3 and 5 of the README's list; details in
[packages/compositor/README.md](../packages/compositor/README.md)). The keyboard layout is the system's, from the file the
installer and localectl write (`/etc/X11/xorg.conf.d/00-keyboard.conf`, then `/etc/vconsole.conf`; `yggdrasil_conf::keyboard`,
which the login screen's start reads too), taken again when it changes.
The screens follow Settings > Displays' `~/.config/yggdrasil/monitors.lua` (modes, scales, places, turns, screens off, copies of another screen, variable refresh), and the standard wlr-output-management protocol lists and changes them; headless, screens are plugged in and out while it
runs, and the windows on a screen that goes move to the first one. Windows come back where a program's last one closed (the
session's `window-places` file), windows opening on a screen set to tile
(`~/.config/yggdrasil/tiling`) tile there. `tests/outputs.rs` and `tests/places.rs`
(with two PNG snapshots) run in CI's `compositor-headless` job and in `tests/apps-podman.sh`. Settings lists and changes the
screens through it (packages/compositor/README.md, item 1).

A **virtual screen** is one without a monitor, for a program that streams it (Sunshine to a tablet, [REMOTE_DESKTOP.md](REMOTE_DESKTOP.md)):
`yggdrasil-compositor ctl virtual-output add NAME WxH@SCALE@HZ [alone]` and `... virtual-output remove NAME`, on the hardware
backend too (`src/virtuals.rs`). With `alone` the other screens are off while it is there, so the windows, the bar and the dock
are on it; removing it, or a key pressed on one of the computer's own keyboards, brings them back. It has a vblank grid of its
own, so programs on it draw at its rate, and costs no drawing while nobody copies it. The pointer is drawn into copies that go
into a GPU buffer, which is how Sunshine takes them. Windows made smaller to fit it keep that size afterwards.

## Frame pacing: each screen at its own rate

A program learns when to draw its next frame from its frame callbacks. Each screen sends them at its own page flips
(`src/state/frames.rs`, `src/pacing.rs`), so a window on a 60 Hz screen next to a faster one draws at 60 and a window on the
faster one at its rate, instead of every screen's frames following whichever flipped last.

- **Which screen times a surface**: the one that drew the most of it. A window straddling two screens stays with one until the
  other shows at least twice as much of it, or is faster and the first does not show twice as much, so it never flips between
  them frame by frame.
- **A pass that drew nothing new** (a key that changed nothing on the screen, a program committing an unchanged buffer) sends no
  frame: the callbacks go out at the vblank that frame would have flipped at, and the screen waits for that vblank before it is
  drawn again. A program's new frame right after input is still drawn at once and flips at the next vblank. A program that
  commits nothing in a loop gets at most one pass a refresh, the full screen window included; another program's new frame on that
  screen waits for the same vblank, up to one refresh.
- **Only the screens a change touched** are drawn (`src/state/screens.rs`): a window's commit draws the screens its picture and its
  menus are on and those whose last picture still has them, an X11 menu's or tooltip's the same, a panel's and its menu's the
  panel's screen, the pointer's move the screens its picture was and is on (near an edge, both). When a window moved or changed
  size, the screens its border, shadow and controls reach are drawn too; at rest they are not, so a window beside another screen
  leaves that one alone. While a window slides, grows or fades, its commits and the animation's own frames draw every screen between where
  it is and where it goes, and none when nobody sees it (behind the lock, on a dark screen). A window that is minimized or on
  another workspace draws none. All of this follows from where the compositor draws a window, for X11 windows as well: Smithay's
  `Space` believes any shadow an X11 window names and can have it on the wrong screen. Keys, buttons and the wheel still wake every
  screen, and so do a menu that goes, the commit of a drag's icon, and a window's or a menu's while the window switcher or the workspace
  chooser is open. All screens drawn in one pass show the animations at the same time, so an animation ends on all of them.
- **Over a full screen window at a fixed refresh** anything that is not that window's own frame (the pointer, a notification, a
  panel) waits for its next frame, or is drawn by itself shortly before the vblank it would have been shown at anyway (the time the
  screen takes to draw and 2 ms more): a flip that is queued cannot be taken back, so one queued early for the pointer kept the
  game's next frame waiting for a whole refresh. It goes on when the game stops, at every refresh. A frame that was drawn too late
  for its vblank (a slow GPU) is shown a refresh later, and the next ones are drawn earlier. A frame of the game that comes within
  those last milliseconds still waits a refresh. Under variable refresh the rule is another one ("Games on the hardware backend" in
  the compositor's README).
- **A surface no screen shows** (covered by an opaque window, on a screen switched off or unplugged a moment ago, behind the
  lock, in a window minimized or on another workspace) gets about one callback a second while it asks, from a timer that runs
  only then; once it stops asking nothing runs. A surface with no picture yet gets none until it shows.
- **A wallpaper and a lock screen** (surfaces on the background layer, and those of ext-session-lock) are told only when a screen
  shows them, and never otherwise. A wallpaper that goes through the day asks before it makes its next picture, so nothing is made
  under a full screen window, on a dark screen or behind the lock, and it learns at once when it is seen again.
- **Headless**, each output has its own rate (`--output 640x480@1@30`, 60 Hz unless given) and flips on its own simulated vblanks,
  so the tests above run in CI. `tests/pacing.rs` holds them: the rates per screen, a window moved and straddling, a commit
  drawing only its screen (X11 windows and menus in `tests/x11.rs`), an animation only those on its way, the first vblank after a key, a full screen window's frame after something else changed over it, the empty-commit loop, the covered and dark windows, the waiting wallpaper, the frame-times
  stream and a colour filter's rate.
- **Measuring**: `yggdrasil-compositor ctl frame-times NAME` prints a line for each page flip of a screen (when, the gap since
  the one before, whether it carried a new frame of the full screen window and how long after that window's commit). The format
  is in [CONTRACTS.md](CONTRACTS.md).

## Presentation timing: wp_presentation, fifo and commit timing

Games, video players and nested gamescope time their frames by three protocols (`src/state/present.rs`, `src/timing.rs`):
wp_presentation says when a picture reached the screen, wp_fifo_v1 holds a program's next update until its last is on its way,
and wp_commit_timing_v1 holds an update until the time the program names. Smithay keeps their state per surface and blocks the
commits; the compositor decides when each is released, which is where a compositor that draws only on change differs from
Smithay's example one (anvil), which draws every refresh.

- **Only what uses them**: a surface joins a short list the first time it commits with one of the three, and a frame walks only
  that list, not every window's tree. A dead surface leaves it.
- **Which screen**: the one that times the surface's frame callbacks (above); the program's own pointer picture, the screen under
  the pointer; none at all while another terminal shows.
- **Feedback** goes with the frame: after a render the screen that times each surface is settled first, then the feedback of
  the surfaces it shows is taken (the other way round a surface that has just come would lose its first answer), and the page
  flip answers it with the kernel's time, sequence and flags. A pass that drew nothing keeps it for the vblank its frame would
  have flipped at, or for the next frame's flip if one comes first.
- **Fifo at the latch**: an update is released when the frame that shows it is queued. Released at the flip instead, an update
  the program made after the frame was queued would be released too, and the next would replace it before it is drawn.
- **Timed commits**: a hook sees each timed commit before Smithay holds it back and sets one timer for the earliest: a refresh
  before the vblank at or after the commit's time, on the vblank grid each backend keeps with its output. The timer wakes that
  screen; just before the screen draws, every timed commit due by the time its frame goes out is released, so the frame has it.
  A commit no screen shows is released by the timer itself at its time. The timer waits a second at most and is set again, so a
  time far ahead (or not a time at all) asks the event loop for nothing it cannot hold.
- **Out of sight**, the frame-callback timer's tick (about once a second) releases each surface's fifo update and, once the
  surface was out of sight at the tick before too, discards its feedback. One frame a second saves about 98 % of a game's work
  at 60 Hz and is the slowest that keeps games which run their network or sound from their frame loop from timing out.
- **Nothing at rest**: the timers exist only while something waits; a test checks that the compositor does not wake at all once a
  fifo program and a timed commit are done.
- **Releasing runs the program's commit at once**, so it never happens with a backend's state borrowed or a layer map locked:
  the hardware backend releases between its screens' draws, after it has let its state go.

`tests/timing.rs` holds the headless tests, the timing case of `tests/hostile.rs` the hostile ones. Its ignored
`presented_on_the_hardware_backend` runs in the test machine (`tests/drm-vm.sh`, booted in 2d) against the compositor on
the hardware backend: a commit's feedback carries the page flip's refresh (13 333 688 ns at 75 Hz), the kernel's sequence and
the vsync and hardware clock and completion flags (0x7), on 2026-12-19. The switch
`YGGDRASIL_COMPOSITOR_FIFO=0` and where to set it are in the compositor's README (item 15).

## Tearing for full screen games

A game that asks for tearing (wp_tearing_control_v1, often what "V-Sync off" turns on) wants its frame on the screen the
moment it is drawn, not at the next vblank: lower latency, at the price of a tear line. The hardware backend flips such a frame
asynchronously (`src/tearing.rs` decides, `src/udev.rs` asks Smithay's DrmCompositor; the asynchronous flips themselves are
Smithay's pull requests #1948 and #1949, carried in our fork with a port of #1325's protocol code).

- **Which frames**: only a full screen window's own buffer that went to the screen directly in the frame before, with nothing
  drawn over it and the pointer hidden. A composited frame never tears: copying a game that draws hundreds of frames a second
  would cost a full screen copy each, against the rule that Yggdrasil stays light. So tearing shows only where direct scanout
  works.
- **With variable refresh** both stay on: inside the monitor's range a frame goes out at once and does not tear; above its top
  rate it tears instead of waiting.
- **A refusal is remembered**: when the GPU refuses the buffer for an asynchronous flip (its format is not in the plane's
  IN_FORMATS_ASYNC, or the test fails), Smithay copies that frame. Asking again the next frame would switch between direct and
  copied every frame, so that picture is not asked again in the full screen spell; the program is sent the formats the planes
  flip asynchronously (a third dmabuf feedback) and may pick one.
- **The switch** is `tearing = off` in display.conf (Settings > Displays' file), read again as the file changes: the login
  session's environment cannot be set without admin rights.
- **What the log says** is enough to tell on a real GPU whether it works: the start line's `asynchronous page flips: yes|no`,
  `tearing on`, `tearing off: why`, why a game that asks is held back, and a spell's flips a second with their share
  asynchronous.
- **What it does not do**: Kairos forces FIFO on the games it runs, so they never ask; the headless backend never flips
  asynchronously (the tests read what the frame asks); the test machine boots in 2d, drawn in software, so it shows only the
  holds.

`tests/tearing.rs` holds the headless tests.

## Window switching: Alt + Tab

Switching windows should feel as good as on Windows 11, in Yggdrasil's own look (`src/switcher.rs`, `src/icons.rs`):
- **Alt + Tab** opens a panel of cards in rows that wrap and stay centred on the screen of the window with the keyboard. Each card
  is a live picture of its window at the window's own shape (wide windows wide, narrow ones narrow, every picture in the grid
  the same height; 160 px, lower when the rows do not fit, and at 64 px only the rows around the chosen card), under a title bar
  with the app's icon and the window's title. The window used last comes first and the first Tab chooses the one before it;
  Alt + Shift + Tab opens on the window used longest ago.
- While Alt is held: Tab moves on and Shift + Tab back (both round the ends), the arrow keys move in the grid (Left and Right
  to the card before and after, Up and Down to the nearest card of the row above or below, all round the ends), Enter or letting go of Alt switches,
  a click on a card switches to it, a click outside the panel or Escape closes it and nothing changes. Switching raises the
  window and gives it the keyboard; a minimized window comes back, a window on another desktop is shown there.
- **The keyboard while it is open**: no program has it, as on Windows, KWin and Mutter. The window in front
  is told it left the keyboard as the switcher opens (an X11 window loses the X input focus), so the keys meant for the
  switcher, Alt's release among them, reach no program; the chosen window gets the keyboard with Alt up. Before, the window
  kept it, saw Alt go down and up with nothing between, took that for a lone Alt and moved to its menu bar (VS Code with its
  menu bar shown, Vivaldi, GTK and Qt menus), so after Alt + Tab back typing reached the menu, not the text box. Escape, a click
  outside the panel and the switcher closing because its last window went give the keyboard back to what had it (a window
  given it meanwhile, such as one that opened, takes its place; one that went, the window used last); Enter while Alt is held
  gives it to the chosen window with Alt down, as it is.
- **Group cards.** The compositor has no grouping of its own; what it groups is what shares a screen. On each screen of the
  desktop showing, the windows snapped to its two halves (Super + Left and Super + Right; one on each side at least) are one
  card, and the windows tiled there (a tiling desktop, or a screen set to tile in Settings) are one card when there are two or
  more. The group card shows their pictures where they are on the screen, side by side, titled "Group | TITLE and N other
  windows" with the icon of the one used last; choosing it brings them all forward, the one used last in front with the
  keyboard. Every other window, minimized ones and those on other desktops included, is a card of its own.
- **One window, or none**: Alt + Tab is never silent. With one window (or one group) the panel opens with its one
  card, chosen, as on Windows; letting go of Alt keeps it in front, or brings it back when it was minimized. With no window at
  all, a hint says "No windows open": a small panel in the switcher's dark style with one line, centred on the screen the
  switcher would use, for 1.5 s. Win + Tab shows the hint "Task view is not available yet" the same way. A hint is one picture
  drawn when it appears, ended by one timer; the screen is drawn when it appears and once more when it goes, and nothing of it
  is drawn, kept or timed while no hint shows. The control socket's `hint` gives its line while one shows.
  The modifiers that sticky keys hold ([ACCESSIBILITY.md](ACCESSIBILITY.md)) are said the same way in the bottom left corner of every
  screen until they are let go; `held` gives them.
- **The look**: dark panel and cards in the colour scheme chosen in Settings > Appearance ([THEME.md](THEME.md), "Colour
  schemes"), the accent chosen there (else the scheme's, else the operating system's, else Yggdrasil's purple) as the chosen
  card's outline, rounded corners as on the windows. The icon is the one the app's desktop
  entry names (found from the window's app id, then the entry's StartupWMClass, as the dock finds it), from the icon pack chosen
  in Settings, hicolor or Liki; an app without one gets the first letter of its name in an accent circle.
- **What each renderer does.** Both renderers draw the cards the same way: each picture is the window's own texture, scaled
  while it is drawn (with the renderer's linear filter), clipped to the card's rounded rectangle; nothing is copied. The
  damage of a window is scaled with it, so a card is redrawn only where its window changed. With OpenGL ES that is a few small
  textured quads per card; with pixman (the software renderer of the headless mode and of machines without a usable GPU) the
  same pictures are scaled in software. I measured that the software renderer needs no snapshot cards (below), so it draws
  them live too. The card frames, titles and icons are small pictures drawn once per opening (again only for a card whose
  title or choice changed); the panel is four corner pictures and three solid bands, opaque, so nothing behind it is drawn.
- **Lightness**: nothing of the switcher runs, is kept or asks for a frame while it is closed; open, it draws one frame and then
  only when a window changes. Measured headless (release build, pixman, 1920x1080, three 800x600 windows, 5 s each): 0 ms of processor
  time at rest, closed or open; opening it 4 ms; one window drawing about 20 times a second 79 ms closed and 105 ms open (2.1 % of a
  core).
- Win + Tab (the deck) is not built: it shows the hint above. The grid's layout and moves are plain functions of the cards'
  shapes and the screen's size (`switcher::grid`), for its flat grid to use too.

Proof: `tests/keys.rs`, in CI's `rust` and `compositor-headless` jobs: the order (most recent first), Tab and
Shift + Tab going round, Alt + Shift + Tab opening on the oldest, Escape cancelling, the arrows and Enter, switching on Alt's
release; the keyboard nobody's while it is open (the window left gets wl_keyboard.leave and never Alt's release, the
chosen one enters with Alt up; Escape, a click outside, Enter, the chosen or the last window closing meanwhile; an X11 window's
FocusOut and FocusIn in `tests/x11.rs`); a minimized window brought back, a click on a card, a click outside; the snapped pair as one group card (wider than a
tall window's, each window's colour on its side, a PNG snapshot `tests/snapshots/switcher-grid.png`) brought forward together;
the frames drawn (the control socket's `frames`): none while open over still windows, a window's new picture showing on its
card, one frame to close it and none after; one window's single card (kept, brought back from minimized, the switcher closing
when the window closes); with no window the hint (its line, its panel in the middle of the screen, drawn when it appears and
nothing more while it shows, gone after its time with one frame more and none after, gone at once when the switcher opens) and
Win + Tab's. The headless tests run without fonts (fontconfig is given an empty configuration), so the snapshot is the same on
every machine; the titles are drawn when a font is found.

Known limitations: there is no blur or dimming behind the panel (too dear for the software renderer); minimized windows and
windows on other desktops show the last picture they drew (they are not asked for new ones); hovering a card does not choose
it; it has not been tried by hand nested or in the test machine (the host keeps Alt + Tab nested).

## Full screen and the windows over it: one stacking order

The bug this is for: a game full screen, a smaller window opened over it, and then switching back was refused, or the
small window stayed drawn while clicks passed through it into the game. It comes from the drawing order and the input order
(what the pointer hits, which window has the keyboard) coming from different places; here both come from one order.

**How it works.** Smithay's `Space` holds the windows back to front, and it is the only order there is
(`packages/compositor/src/state/stacking.rs`):
- **A program's menus** (xdg_popup, `menu_place`) stay in the room the bar and the dock leave free on the screen they hang on,
  or on the whole screen for a full screen window and a panel's own menu: opened too near an edge they turn over to the other
  side of the pointer, else move, else become smaller, whichever the program allows (`tests/menus.rs`).
- **Drawing** (`scene`) walks it from the front: X11 menus, the Overlay layer, the Top layer (the bar and the dock), each window
  (its controls, its picture and its menus, its border), then the Bottom and Background layers.
- **The pointer and touch** (`under`, behind `surface_under`) walk the same list in the same order, so what a click or a
  finger lands on is what is drawn there; the window controls and the resize grips are found in the same walk (a grip of a window
  behind another takes nothing). A panel that takes no clicks at a place (the volume, a screen's number) is passed over there, down
  to the next one of its layer. What is under a pointer at rest is looked at again after every pass of the event loop (a surface
  may have come, gone, moved or changed its size) and before a press, so that a press goes to what is seen there (YGG-516). A held
  button keeps the pointer with the surface that got the press, and while a finger is down the pointer stays as it is; a game keeps
  the pointer that it locked or confined while its window has the keyboard, also under a pop-up, and hears of no motion while it is
  locked; a hidden pointer stays hidden, a dark screen dark, and nothing wakes for it (`renew_pointer` in `src/state.rs`, tests
  `pointer.rs` and `input.rs`). An X11 window that only moved or changed its size under the pointer is told nothing: the X server
  works out the place in it itself. One that comes under a mouse at rest from elsewhere gets the pointer once the X server has taken
  the window's new place (`x11_taken`: its ConfigureNotify is there), after 100 ms at the latest. Before the next
  click or turn of the wheel it is told the place again, with no movement of the mouse, when the X server may have the mouse
  elsewhere: the window moved within 100 ms after the mouse did, as the X server hears of the two over two connections and may have
  read them the other way round (the click then landed beside the mouse, in up to 17 of 300 tries made for it), or a finger
  touched the screen since, which takes XWayland's only pointer along.
- **What lights a dark screen does nothing else** (YGG-567): with the screens off after the idle time, the first key, click or turn of
  the wheel turns them on and reaches no program, no shortcut and no password field, and neither does its release; the next one
  counts. A modifier is passed on, as it may stay held, but what is pressed while it is held is not. The media keys work in the dark
  as they do on the lock screen (`in_the_dark` in `src/state.rs`, tests `keys.rs` and `lock_input.rs`).
- **The X server has the same order** (since 2026-12-24, YGG-609; `x11_stack` in `src/xwayland.rs`). XWayland gives the
  pointer, the wheel and a finger to the topmost X11 window of its own order, whichever window the compositor sent them to,
  and X11 programs read that order. One place tells it, by what is drawn and not by what was done: after every pass of the
  event loop the X11 windows on show, from the back, then the X11 menus. What is out of sight (minimized, on another
  workspace, not drawn yet) is below them all, and its frame takes no input, so XWayland passes over it. Its program is told
  nothing of that beyond what it was told before (hidden, Iconic), stays where it is on the X screen and may go on drawing,
  so its preview in the dock lives. Only what differs is sent, one change at a time, and it is never waited for: nothing
  while nothing changes, one move for a window that is raised. X11 menus stack themselves: they are drawn in the order the X
  server has them in. When a program restacks its menu the windows go below it again, once in 16 ms at most: a program that
  answers that with its menu behind everything once more went round and round with the compositor, a thousand orders a
  second. A shown window that its program makes a menu (override-redirect) stays a window of its frame until it is taken
  away, wherever its program says it is in there; one taken away, made a menu and shown again at once is a menu at its place
  (before, it was gone for good), but one moved to the very corner of the screen (0,0) in between is where it was before: I
  cannot tell that from one that was not moved. Before, a raised window was put in front of everything there, menus too, and
  a window out of sight stayed where it was: an X11 window that is not the active one gave every movement and turn of the
  wheel to the minimized one over it (and some clicks), and a notification lost all of them to the window under it once that
  was clicked. The other ways I weighed: unmapping such a window, as window managers of the X server do, ends its picture
  (its preview stands still, it draws into nothing, and it needs a new surface to come back); moving it off the screen
  changes the place its program is told; a window of ours between them, as KWin and mutter have one, does the same as the
  empty input shape with one more thing to keep at its place and size. A movement of the mouse onto a window that another X11
  window lay over a moment ago is told once XWayland has the new order, 100 ms later at the most, so the other one hears
  nothing of it; the pointer on the screen does not wait. Tests: in `tests/x11.rs` from
  `the_x_server_stacks_the_windows_as_they_are_drawn` on.
- **The pen** (`src/pen.rs`) moves the pointer, so all of this goes for it too, at rest near the glass as well, with its tip as the
  button. Only who hears it differs: a program that took tablet-v2 hears the pen itself while it is over it, and the pointer is then
  in no program; every other one hears the pointer. Which of the two is settled while nothing of the pen is held, so a stroke stays
  in one piece. The mouse takes the pointer back as it moves, and leaves a stroke alone. A program moves, resizes and drags with
  the tip as with a button, by the serial of its press, and only with one on itself (tests `tablet.rs`).
- **A press on an X11 window waits for the X server** (since 2026-12-23, YGG-481; `src/state/waiting.rs`). XWayland decides
  itself which X11 window a press is for, by the places and the order it knows; just after a window moved, was raised or went
  away, or a game picked another resolution, those are the old ones, and the press went to another window. So a button, the
  wheel, a finger or the pen put down on an X11 window waits until the X server has that window as it was last placed and in
  front there, 100 ms at the most, and what comes after it waits behind it, the mouse's movements and keys included: every
  program hears all of it, once and in its order. That a game picked another resolution is known even before the X server
  says so: XWayland stretches its window no longer. The wait is a few milliseconds, and only right after a window got a new
  place, size, resolution or scale, or while another X11 window that was over it at that very place may still be so for the X
  server; every other click goes out at once. While XWayland stands still the wheel waits only once: its next turns go out at
  once until XWayland answers, or each of them would hold up the keys behind it, and a wheel that scrolls the wrong window
  does no harm. A click, a finger or the pen waits 100 ms each time: I would rather have it that much late than in a window
  that I do not see. (Sent after its 100 ms it can still go there, when XWayland reads it before the new order.) A press is
  for what was seen as it was made: when its window has gone by then (closed, minimized), or something came over it, nobody
  hears the press, nor its release. An X11 window takes presses in all of the place it was given, also while its
  picture is still the smaller one from before (tests `x11.rs`). XWayland itself drops a click that it reads together with the
  pointer leaving for a Wayland window: one on a window just placed is lost when the mouse has left it within a few milliseconds
  and XWayland is held up just then. A hand is not that fast.
- **A click or a tap** gives the keyboard to what `under` found: a window is raised, told it is active and given the keyboard
  in one step; a panel only when it is in front there and asks for the keyboard. A click in an X11 menu leaves the keyboard
  where it is; one at a place where the menu lets clicks through is on the window behind, which is raised.
- **Raising** happens only together with the keyboard: a click, Alt + Tab, the dock, `activate`, a new window opening, a
  minimized one restored. Everything that only moves or resizes a window (maximize, full screen and back, snapping, tiling,
  keeping windows clear of the bar and dock, screens changing size) keeps its place in the stack (`relocate`).
- **Full screen** covers the whole screen. While the window in front on a screen is full screen, that screen's bar and dock go
  behind the windows, for the eye and for the pointer alike; another screen keeps its bar. A window opened over a full screen
  one is in front of it with the keyboard (and the bar shows again over the game while it is); a click on the game outside it
  brings the game forward and hides the bar again. A full screen window asking for full screen again, or leaving it, from
  behind stays behind.
- **The keyboard** goes, when the window with it closes or is minimized, to the window then in front, which is told it is
  active. While the screen is locked no window takes the keyboard from the lock.

Before (found by these tests and fixed 2026-11-19): maximize, full screen, restore, snapping, tiling, keep-clear and a screen
changing size raised windows without the keyboard (a window behind a full screen game came out in front of it when the dock
changed, or the game came out in front of the window with the keyboard when the screen changed size, when it asked for full
screen again or left it); a full screen window on one screen decided the bar of every screen (a bar on the other screen was
drawn but took no click); a click on the bar's place over a full screen game could give a panel the keyboard; a hidden window's
resize grip took clicks meant for the full screen window in front; the window under a new one was never told it was no longer
active, nor told it was again when the new one closed; a window closing behind the lock took the keyboard from it; a menu
(xdg_popup) never got its first configure and so never showed. Opening, clicking, Alt + Tab and `activate` were already right.

**Proof**: `packages/compositor/tests/fullscreen.rs` (10 tests, CI's `rust` job). Each check looks at four things at once: the
pixel at a probe point of the screen, the surface a click there reaches, the surface a key reaches, and which window the
programs were told is active. Covered: a window opened over a full screen one; switching back and forth by Alt + Tab, by
clicking and by the control socket's `activate`; minimize and restore; closing the window with the keyboard; leaving full
screen and asking for it again, in front and behind; a menu that reaches past its window over the game, and a dialog with its
parent; two screens; the dock growing; the screen getting smaller; a decorated window's hidden grips; the lock while windows
open and close behind it; a finger tapping the small window, the game outside it, where it was and where the hidden bar is.
The tenth test checks which commits are the full screen window's frames, the only ones that start a refresh under variable
refresh on the hardware backend (packages/compositor/README.md, "Games on the hardware backend"); `tests/x11.rs` checks the
same for a full screen X11 window, the kind a Proton game opens.

Dialogs (YGG-156): a window's dialogs stay in front of it. Raising a window (a click, Alt + Tab, the dock, `activate`) raises
with it every window whose parent chain reaches it: an X11 window's WM_TRANSIENT_FOR, a Wayland window's xdg parent. The
keyboard goes to the frontmost dialog that must be answered first: a modal one (`_NET_WM_STATE_MODAL`), or any dialog of a full
screen window or of a window that Wine has disabled. Wine never says that a dialog is modal, but while a window is disabled it takes
"close" off what may be done to it (`_MOTIF_WM_HINTS`; YGG-398), so its own `_WINE_HWND_STYLE`, which only Valve's Wine writes,
is not needed. Wine's windows are known by their class: a program's file name (`.exe`, `.tmp`, `.com`, `.scr`), `steam_app_…` or
`steam_proton`. A tool window that belongs to a disabled one is no helper when no other dialog is there to be answered: it has the
keyboard as it opens. A Wine or Proton message box over its full screen game was put behind the game by a click on it, and the game,
which Wine disables while the box is up, looked frozen. Wine's helper windows (a tool window or one that must not be activated,
which Wine marks skip-taskbar and skip-pager; a 1x1 window; one whose input hint says it takes no keyboard) are drawn, but take
no keyboard when shown while a window has it, get no window controls and are in neither the dock's window list nor the
switcher; a click on one still gives it the keyboard. `_NET_ACTIVE_WINDOW` (Wine 10 and later bring a window forward so) is
granted to the program that has the keyboard (the request names its active window, or comes from the same `_NET_WM_PID`, unless
the X server knows the two as different processes: the number a program in a sandbox gives itself is that inside its sandbox);
from any other the window is marked as wanting attention instead. Proof, in
`tests/x11.rs`: `a_dialog_stays_in_front_of_its_full_screen_window_and_takes_the_keyboard` and the four tests after it.

The X input focus stays with the window that has the keyboard (YGG-398). An X11 program can move it without telling the window
manager. A menu that takes it for itself (dmenu's) keeps it while it is open; when the focus is then left with the root window, with
nobody or with whatever is under the pointer, it goes back to the window with the keyboard, which had no keys until another window
was used. That happens after 50 ms, so that a program which closes one menu and opens the next can give it to that one itself. A
program that takes it away again each time is left alone after three times in a second (`src/x11asked.rs`).

Known limitations: a menu has no grab (a click outside it does not close it, and it does not take the keyboard); a dialog of a
window that is not full screen takes the keyboard from it only when it says it is modal or the window is one that Wine has disabled;
a disabled Wine window whose message box does not say whose it is still takes the keyboard when clicked; an X11 program that gives
the X focus to another program's window is not stopped; the window a workspace shows with the keyboard is the one used last there, which is also the one in front unless a tool raised
another without it; an X11 window cannot ask to stay always on top (`_NET_WM_STATE_ABOVE` is ignored). Not tried headless: real
games through Proton and XWayland (a full screen X11 window is drawn opaque).

## Nested in a window, X11 programs, drag and drop

It opens a window on the running desktop (winit backend) and serves its own Wayland socket; programs started with `--run` use it:

    yggdrasil-compositor --run /usr/bin/yggdrasil-settings --run dbus-run-session -- /usr/bin/yggdrasil-panel

Nested, it cannot touch the session it runs in: it is just another window on the running desktop.

What works (each checked by hand in the nested window):
- **Windows** (xdg-shell): toplevels open cascaded, a click raises one and gives it the keyboard, closing hands the keyboard to the next; popups are placed.
- **Panels and backgrounds** (wlr-layer-shell): the whole Labyrinth desktop runs in it: the wallpaper, the top bar, Fylgja's notch and the dock from `yggdrasil-panel` drew correctly beside a Settings window.
- **Screen lock** (ext-session-lock): `yggdrasil-lock` locked, typed the test password and unlocked (exit 0). While locked only the locker's own picture is drawn and only it gets input.
- **Idle** (ext-idle-notify): `yggdrasil-idle` was told when the user went idle, and its dimming overlay (layer-shell + viewporter) was accepted.
- **Moving a window** by its own title bar (the xdg `move` request): dragging Settings' title area moved the window; checked with a real pointer drag. **Resizing, maximize and full screen** (the matching requests, remembering and restoring the old size) are written but not tried by hand. A program's own move and resize requests are followed only while the button is held on one of that program's own surfaces (a subsurface or a menu of it counts): Smithay hands the request on with nothing but its serial, and every program can learn the serials. A request made with another program's press moves and resizes nothing (`tests/grabs.rs`), nor does one made with the compositor's own Super+drag or grip, which starts on no program's surface. The same goes for a finger on a touchscreen: a request made with a finger down on one of the program's own surfaces is followed until that finger lifts or the touchscreen cancels it (the program hears nothing of that finger meanwhile but its lift; other fingers go on as they were), and one made with another program's finger moves and resizes nothing (`tests/grabs.rs`, headless). Only a finger still down counts: Smithay keeps the first finger's serial until every finger is up, so a request made with a finger that has already lifted while another is still down (a palm beside it), even once a new finger has taken its slot, moves and resizes nothing, and once every finger has lifted the next finger reaches the program under it (`tests/grabs.rs`). A window moved or resized by hand, with the pointer or a finger, is drawn where the hand puts it at every frame, not animated after it; a button or a finger held anywhere else stops no other window's animation (YGG-144: a thumb resting on the touchscreen froze them all) (`tests/look.rs`, animations on).
- **Our own programs dragged by a finger** (YGG-500): their toolkit asks for a move with the pointer's press only, so
  yggdrasil-ui asks the control socket instead (`finger-move`), and the window follows the finger down on it as for a program's
  own request: a maximized one goes back to its earlier size under the finger, a full screen one stays. Their edges are
  resized by yggdrasil-ui itself, which places the window about 60 times a second. Source: `move_with_finger` in
  `src/state.rs`, `packages/yggdrasil-ui/src/touchmove.rs`. Tests: `tests/tools.rs`, and Settings itself in `tests/apps.rs`.
- **Dragging a window out of its place** (YGG-498): a maximized window, or one snapped to a half, goes back to its earlier size
  once it has been dragged 8 pixels, and the move goes on in the same drag: the pointer keeps its share of the window's width
  (held at 70 % of the wide window, it is at 70 % of the small one) and its height on the title bar. A click, a double click or a
  shaky press leaves it. One maximized since it opened has no earlier size: its program picks one. On a tiling workspace a
  dragged window floats, as with Super+T (a tile at the size it has, a maximized one at its earlier size), and the other tiles
  take its room. A full screen window has no title bar and is not moved: its program's request is refused, and Super+drag's press
  goes to the program. The same for a program's own title bar (Wayland and X11), the compositor's grip and bar, Super+drag, and
  a finger with which a program asks for a move. Source: `Move` in `src/grabs.rs`, `move_of` and `drag_out` in `src/state.rs`.
  Tests: `tests/grabs.rs`, `tests/controls.rs`.
- **Resizing a maximized, snapped or full screen window** (YGG-501): Super+right-drag on a maximized window, or one snapped to a
  half, restores it first, once the drag has gone 8 pixels: it is back at its earlier place and size, and the drag resizes it
  from there by the corner nearest to the press, the far corner staying where it was. One maximized since it opened has no earlier
  size and is resized from the one it has, and a tile floats, as when it is dragged. A full screen window stays as it is:
  Super+right-drag's press goes to the program, and a program's own request is refused. Dragged by its edge (the resize grips, a
  program's own request, Wayland and X11), a snapped window is resized where it is, so the edge stays under the pointer. Source: `Resize` in `src/grabs.rs`, `resize_of` in `src/state.rs`. Tests:
  `tests/grabs.rs`.
- **Window list for the panel** (`wlr-foreign-toplevel-management`, written here because Smithay does not ship it): the panel found it, the top bar showed the active window's title ("Settings") and the dock lit a dot under its icon. Activate, close, minimize, maximize and full screen from the panel are written (minimized windows are kept aside and brought back by activate) but not tried by hand.
- **Shortcuts handled by the compositor** (`shortcuts.rs`): the Super key on its own (start menu, through the panel's D-Bus service), Super+E/I/L/V/S/C/F/Q, Alt+F4, Alt+Tab, Super+arrows (maximize, restore or minimize, snap left and right), Super+Return. `~/.config/yggdrasil/shortcuts.conf` changes or removes any of them; Settings > Peripherals > Keyboard > Shortcuts writes it. Checked in the nested window with test bindings (the host desktop keeps the Super key and Alt+Tab to itself): Ctrl+Shift+Left snapped the focused window to the left half, and Ctrl+Shift+Space opened the panel's start menu. The Super tap, Alt+Tab and the rest are written but could not be tried there.
- **Window controls** drawn by the compositor for programs that ask for server-side decoration (`xdg-decoration`, mostly Qt programs): no title bar, only a grip and the minimize, maximize and close buttons in a top corner of the window with no background of their own (they take on the look of the program under them), level with the program's own menu or tool bar; the program keeps the whole height of its window. They are on the side chosen in Settings > Appearance > Layout > Window buttons (YGG-749; without a choice left in the macOS-style layout, right in the Windows-style one): from the left close, minimize, maximize and the grip, or up to the right corner the grip, minimize, maximize and close. The buttons follow Settings > Appearance > Layout (YGG-346): round ones in macOS's colours in the macOS-style layout; in the Windows-style layout Windows 11's, 46 pixels wide each in the window's very corner, a line, a square (two overlapping ones while the window is maximized) and an X one pixel thin, light on a dark top strip and dark on a light one (the colour the corner was found to have, below; the desktop's style before that), dimmed while the window is not in front, a faint grey behind the button under the pointer and Windows' red behind close, its corner rounded as the window's. A change of layout reaches open windows at once (panel.conf is watched with the other settings), and their corners are looked at again for the other size. Drag by the grip (double click maximizes); or hold Super and drag anywhere with the left button to move, the right button to resize; grips just outside the edges resize too. A program that asks to draw its own controls (Minos, Settings, the Marketplace) gets none. `YGGDRASIL_COMPOSITOR_DECORATE=all` gives every window the pill (for testing). Checked in the nested window with Wireshark: the pill sat beside its menu row. Moving by the grip, Super+drag and the edge grips are written but were not tried by hand.
  - **Pressing one** (YGG-347): a button does what it is for when the left mouse button is let go on it. Held down it is drawn
    pressed, no other button answers meanwhile, and let go beside it nothing happens. The other mouse buttons do nothing there. A
    window that moves or changes its size under a pointer at rest (maximized by its own button) shows what is under the pointer
    then. The buttons are drawn at the scale of the window's screen, their lines in whole pixels.
  - **Where the buttons go** (YGG-225): a program with buttons of its own in its top right corner had them covered
    (Spotify through XWayland: its bell, friends and profile). The compositor now looks at the window's top strip a moment after
    it shows, twice more while the program fills it in (1.5 and 5 seconds later) and again after its size changes: the corner on
    the chosen side when it is calm (one colour, nothing drawn on it), else the other one when that is, else a **bar** above the program's
    picture, in the colour of the program's own top left pixel, with the buttons at its end on that side. I decided against looking for
    a free spot anywhere along the edge. A window only moves on (chosen corner, other corner, bar), never back, so its buttons never jump
    while it redraws; another side chosen in Settings starts it anew. The bar is part of the window: it is listed, placed, maximized and snapped with the bar and picture together,
    the program is told the height less the bar (an X11 program's X window sits below it), the bar moves the window when held
    and double click maximizes, and a full screen window has none. Each look draws only that window's top strip (its width by
    40 pixels) and reads it back, on the GPU or in memory; nothing is looked at while nothing is due, and one timer wakes the
    compositor for the next look. Source: `src/corners.rs` (the decision), `src/state/bar.rs`, `readback::corners`. Tests:
    `tests/controls.rs` (a calm corner, buttons top right, buttons in both corners: the bar, the program's new size and a click
    on its first button landing in its own pixels; the Windows-style buttons: their glyphs, the grey and the red under the
    pointer, maximize and restore, close; the layout switched both ways with a window open) and `tests/x11.rs` (an X11 window's bar, its X window moved below it).
- **Resize grips around every floating window**: before, only the windows the compositor decorates had grips, so a program that draws its own frame without a shadow to resize by (Vivaldi and other Chromium browsers, Electron programs such as VS Code where they draw no shadow) could be resized only from a strip 3 or 4 pixels wide inside its edge, and the pointer did not change just outside it. Now any window that floats (not tiled, maximized, full screen or snapped) has the compositor's grips 6 pixels out from its edges wherever its own surface does not reach: a program with its own resize border in its shadow (GTK, VS Code where it draws one) keeps it. The pointer shows the arrows for the edge over a grip and while a window is being resized (`resize_look` in `state.rs`). Checked headless with a real Vivaldi (its right edge dragged from 3 pixels outside it: 1260 to 1337 pixels wide, the arrows from 5 pixels inside to 5 outside) and VS Code (Wayland and X11, at scale 1 and 1.25); `tests/grabs.rs` covers it.
- **Window switcher** (Alt+Tab): holding Alt shows a card for each window, most recently used first; Tab moves on, Shift+Tab goes back, Escape cancels, letting go of Alt picks. Checked with Ctrl+Tab in the nested window (the host keeps Alt+Tab).
- **Workspaces** (four): Super+Ctrl+1..4 and Super+Ctrl+Left/Right switch, Super+Ctrl+Shift+1..4 send the focused window to another one; the dock still lists every window and activating one on another workspace goes there. Checked: sending a window away, and showing only it on the other workspace. The panel's workspace buttons follow these too (through yggdrasil-wm and the control socket, headless; tested).
- **Multimedia keys** are bound to `yggdrasil-mediakey` (in the panel package) (volume, mute, microphone, the running player, brightness). They could not be tried in the nested window, because the host desktop takes those keys; held keys do not repeat yet.
- **Workspace profiles** (`tiling.rs`): each workspace is **standard** (windows float) or **tiling** (a "dwindle" layout: the first window takes the left half, the next the top right, and so on, with gaps). `~/.config/yggdrasil/workspaces.conf` sets a default (standard, tiling, or **ask** each time an empty workspace is opened) and an exception per workspace; Settings > Appearance > Workspaces writes it (and the Tiling switch beside the layout choice in Settings > Appearance sets its default to tiling or standard) and the compositor reads it again when it changes. Super+T floats or tiles one window. A program in a tile is told that it is held on all four sides (xdg-shell's tiled states), so it keeps the tile's size; before (YGG-775) the window opened last took the size it wanted back and lay over the screen's edge, and one that was maximized went back among the tiles only at the next change. The tiles are laid out in the room the bar, the dock and the taskbar leave, and again whenever that room changes (a dock that auto-hides, `dock_autohide`, gives them its edge; `the_dock_auto_hides_and_the_tiles_follow`). Checked in the nested window: with "ask" the question appeared on the empty workspace, Right and Enter chose Tiling, and the three windows that opened afterwards were laid out side by side.
- Pointer and keyboard (from the host window), wheel, wl_output with xdg-output, clipboard (data device), viewporter, shm.

**X11 programs (XWayland)** (xterm, glxgears, the panel inside the compositor; see
"Tried by hand" below) (`src/xwayland.rs`; for Steam's client, games through Proton
or Wine, and older programs). The X11 display is bound when the compositor starts and printed as `DISPLAY=:n`; programs given with
`--run` and programs started by shortcuts get that DISPLAY (never the host's), and XWayland itself starts when the first X11 program
connects (below). `YGGDRASIL_COMPOSITOR_XWAYLAND=0` leaves it out. What is written:
- An X11 window is placed, tiled, listed for the panel (dock, top bar), shown in Alt+Tab and given the keyboard like a Wayland
  window; the keyboard also sets the X input focus, without which XWayland passes keys to none of its windows. It gets the window
  controls unless it says it draws its own (Motif hints: Steam and most games do). Activate, minimize, maximize, full screen,
  snap, close, the window controls, Super+drag and the program's own move and resize requests use the same code as for Wayland
  windows. An X11 program's own move or resize request (`_NET_WM_MOVERESIZE`) is followed only while the button is held on
  that X11 window itself; any other is ignored, as one sent while the button is held on a Wayland window (`tests/grabs.rs`),
  on the desktop or on the lock screen. Known limitations: X11 does not tell which X11 program sent the request, so while the
  button is held on an X11 window, another X11 program may still move that window; and a request made with a finger on an
  X11 window is not followed (a Wayland program's is). Hiding or destroying it is the same
  clean-up as a closed Wayland window.
- Menus and tooltips (override-redirect windows), and menus, tooltips, notifications and splash screens that go through the window
  manager, are drawn where they ask, on top, never get the keyboard and are not listed; a click on one goes to it.
- A window the compositor placed (tiled, maximized, full screen, snapped) keeps its place when it asks for another; others may change
  their size but not move themselves.
- **What a window asked for before it was shown**: a game that wants to start full screen, or a program that wants
  to start maximized, sets `_NET_WM_STATE` before its window is shown. Smithay's window manager reads it when the window is
  mapped (on Smithay main), and the window is full screen or maximized from its first frame (`src/xwayland.rs`,
  map_window_request); when that ends, it goes back to the place it would have had. A window that asks to start minimized (WM_HINTS' initial state) is minimized as soon as XWayland has made its surface: never drawn, the keyboard left where it was, and told Iconic from the start (WM_STATE), never Normal first, which Wine would take as restored. A game (below) as big as
  the screen that said nothing is still taken as going full screen; other programs no longer are (`tests/x11.rs`).
- Clipboard and middle-click selection both ways between X11 and Wayland programs; an X11 program can read them only while one of
  its windows has the keyboard. The program with the keyboard is now the one offered the clipboard (this was missing for Wayland
  programs too: Smithay offers it only to the focused program).
- Full screen X11 windows are drawn opaque (a shader that ignores the alpha channel), so a game that leaves junk in it no longer
  shows the desktop through in patches. X11 windows without an alpha visual were already opaque (XWayland hands them over as XRGB).
- **Games are drawn opaque windowed too**: a Steam game (X11 class `steam_app_<id>`) or a Windows program through Wine
  or Proton (`<name>.exe`), whatever its alpha channel holds. Anything else that needs it goes in `~/.config/yggdrasil/opaque.conf`,
  one app id (X11 class) per line, read again when it changes.
- **Dock icons for X11 programs** (in the panel): a window is matched to its desktop entry by
  its class (`StartupWMClass`), and a Steam game's window (`steam_app_<id>`) to the shortcut Steam made (`steam://rungameid/<id>`);
  a game without a shortcut gets the icon Steam saved (`steam_icon_<id>`). A native Linux game names its window after itself, not
  `steam_app_<id>`: when no desktop entry matches a window, the panel takes the window's process from the compositor's window list
  and reads the `SteamAppId` Steam started it with (only that variable), then matches as above (2026-11-22; checked on the
  headless compositor with a made-up game entry and icon).

**Tried by hand (in a nested window):**
- xterm shows with the window controls; typing reaches it (keyboard focus and the X input focus).
- Clipboard both ways: `wl-copy` on the compositor's display was read by `xclip` on its X display, and the other way round.
- `xterm -fullscreen` (it sets `_NET_WM_STATE_FULLSCREEN` before its window shows, as games do) opened full screen.
- glxgears (OpenGL through XWayland) ran at about 90 frames a second, drawn and moved like any window.
- Close on glxgears, which does not take part in WM_DELETE_WINDOW: Smithay destroyed its window and left it running with no
  window. **Fixed:** a program that takes part is asked politely and one that does not has its connection ended (XKillClient,
  as KWin and other compositors do); glxgears then ended with "fatal IO error", as under KWin. This is fixed in our
  Smithay fork itself (X11Surface::close; the fork is described below), with another of Smithay's X11 bugs: every X11 event was
  dropped after the window manager set the primary screen until it made another request (it ignored that request's sequence
  number, which every following event carries). A third, a new window's first place and size converted with 1.25 taken as 1,
  is fixed in Smithay's main branch itself. The compositor's workarounds for all three are gone (`tests/x11.rs` fails without
  the fixes and passes with them).
- Minimize: the window went away and showed `_NET_WM_STATE_HIDDEN`, but kept `_NET_WM_STATE_FOCUSED`. **Fixed:** a minimized
  window is marked inactive and the window now on top becomes the active one.
- The panel inside the compositor: the minimized xterm was in the dock; a click brought it back with the keyboard, and the top
  bar named it.
- **Steam and games:** Steam's client runs: its window, its menus (in place, with hover), its pop-ups (closed with
  their own buttons), the dock entry with a dot per window, the top bar's name.
  - Steam asked for a 1373x1080 window on the 1280x800 screen, and its launch-options question, centred on that window, landed
    off the edge where nobody could answer it, so the game never started. **Fixed:** a window is never bigger than the space the
    panels leave free and is placed wholly on it (`xwayland::fit_in`, at map and when it asks to grow).
  - Poly Bridge 2 (native, Unity): full screen as asked, covering the panels, no see-through patches; the mouse reached it.
  - Dead Space 2 through Proton 11: the Wine dialogs ("Activation successful!") showed with the window controls; the game's
    window (`steam_app_47780`) went full screen and minimized itself when Steam took the focus (old DirectX 9 games do), the
    dock showed it with the game's own icon and brought it back full screen with the keyboard. It then drew only a thin strip
    at the top left. The strip was the game's picture cut to a minimized window's size: Wine
    learns a window was restored from ICCCM's WM_STATE going from Iconic back to Normal, and Smithay 0.7 wrote WM_STATE only
    on map and unmap. **Fixed:** minimizing sets WM_STATE to Iconic and restoring sets it to Normal (`x11asked.rs`); the game
    now comes back whole, and keys reach it. Smithay main's `set_hidden`, which minimizing and restoring call too, writes the
    same WM_STATE itself; the compositor's own write is kept, sent at once, as the one tried with the game (Smithay main's has
    not been tried with Wine).
  - Two small gaps, closed 2026-11-24: Proton's own dialogs (class `steam_proton`) go with Steam in the dock, with Steam's icon
    (`packages/panel`, apps.rs); and the dock's window list, with the pointer on it, goes when a game goes full screen
    (`tests/apps.rs`, with an X11 window asking through `_NET_WM_STATE` as games do).
- Not tried by hand: drag and drop (built 2026-11-24 and tested headless: `tests/dnd.rs`, below) and resizing an X11 window
  from its edges (`tests/x11.rs` drags the compositor's grip).
- Small gaps seen: the dock shows a plain icon for xterm (its desktop entry names an XPM picture the panel does not load). The
  dock's hover preview of an X11 window, once empty, shows it (tests/x11.rs and tests/apps.rs).
- At 175 % a full-screen window and the wallpaper left the last column or row of pixels uncovered on a few sizes of screen (the last
  column at 1280x800): 1280 / 1.75 is 731.4, programs are told whole numbers, and 731 points are 1279 pixels. Closed 2026-12-31: where
  the chosen scale leaves pixels out, the screen is drawn at the nearest 1/120 that leaves none (the protocol tells fractional scales in
  120ths). At 175 % that is 212/120 (1.767) at 1280x720, 211/120 at 1280x800, 208/120 (1.733) at 2256x1504 and 209/120 at 3840x2400;
  every other size and scale is drawn as chosen. Settings and monitors.lua keep 1.75; programs (wp_fractional_scale, xdg-output,
  wlr-output-management) and the control socket's `screens` and `outputs` see the scale that is drawn
  (`covering_scale` in `packages/yggdrasil-conf/src/display.rs`; `tests/outputs.rs`).

X11 programs are told the desktop's pointer theme and size (Xcursor.theme and Xcursor.size in XWayland's X resources, at
X11's scale, set again when the theme changes; `tests/x11.rs`). X11 programs draw at the screens' resolution (since
2026-11-22): XWayland is told the screens in pixels and Xft.dpi to match, so on a 1920x1200 screen at 125 % a game is offered
1920x1200 and a GTK program keeps its size; `stretch = true` in `~/.config/yggdrasil/xwayland.conf` (Settings > Displays > Older programs) keeps the old way (the
scaled-down 1536x960 stretched, Xft.dpi 96, no larger resolution offered to a game). Xwayland 26.1 makes the X screen as large
as each screen's mode and offers that mode to games, so with `stretch` XWayland is told the scaled-down size as the screen's
mode as well (`xwayland::x11_mode`, on XWayland's wl_outputs only; with a new scale alone, before the screen's new size, so it
takes both at once; a screen's new mode, or a screen turned on, still gives XWayland the screen's own for a moment, as Smithay
tells every client that first); told the screen's own, Xwayland 26.1 made a 1920x1200 X screen around the 1536x960 one and
offered 2048x1152 and 1920x1200 (YGG-478). `tests/x11.rs` checks both ways (the X screen, the resolution RandR prefers and
the largest it offers, Xft.dpi; at the start and while the scale, the mode and `stretch` change); I ran it under Xwayland
24.1.15 and 26.1.0.

**A game that picks another resolution** than the screen's (through RandR, as SDL, GLFW and SFML do) and goes full screen fills
the screen (since 2026-12-22, YGG-481). XWayland does not switch the screen: it names the resolution in a property of that
program's windows (`_XWAYLAND_RANDR_EMU_MONITOR_RECTS`) and stretches a window that sits at the screen's corner and is exactly as
big as the resolution. So the X11 window manager in our Smithay fork (below) gives a full screen X window that size, in X pixels
as XWayland wrote it (at 150 % 1024 of them would come back from logical pixels as 1025, which XWayland would not stretch). For
the compositor the window is as big as the screen all the while: listed, clicked and copied so, and back at its own place and size
after full screen. Before, the X window was as big as the screen as well, and a game drew in its corner, or all of the screen's
pixels whatever was picked. The picture fills the screen whatever its shape: 4:3 on a wide screen is drawn wider, without bars. A
resolution larger than the screen (the screen's mode, its scale or `stretch` changed after the game picked it) is shrunk to it the
same way. It follows the next resolution the game picks, the screen's own again, and what XWayland does not tell a second time:
the screen's scale, mode or `stretch` changed meanwhile, the screen turned, another one beside it made wider, its own unplugged.
A program that picked nothing is left alone. Any program can write that property on its own window; what XWayland would not write
(another type or length, no size, one larger than an X11 window can be, a place that is no screen's corner) is ignored; the
largest is 32767 wide or high and 536,870,911 pixels in all, as XWayland cannot make a larger window's picture. Writing it all the
time does not hold up the desktop: the compositor does not wait for XWayland's answer to it, and asks for the next one only when
that is there. (It waits in two places, where the answer decides the first size a window is told: as a window is shown, and when a
full screen one gets a new place while an answer is on its way.) A menu the game opens as a window of its own is not stretched with
it: it is drawn, and clicked, at its place on the X screen.

**An X11 menu that is open while the scale changes** stays at its place on the X screen, where its program put it, and is drawn and
clicked there, in the size that its picture has at the new scale (`overlay_rect` and `recount_picture` in `src/xwayland.rs`,
`tests/x11.rs`).

The game hears the pointer and a finger at its own resolution's places. XWayland works that out only when the pointer moves: a
press right as the pointer came in, or with a pointer that rested while the game became full screen or picked another resolution,
went by the old place, to whatever X11 window lay there behind the game. So our fork sends the place once more as a move when the
pointer comes in, and the compositor sends it again whenever the stretch of the window under the pointer begins, ends or changes
(the game closed or minimized too), once XWayland works with the new one: sent earlier, it would be taken unstretched. The game
hears that as a move to where the pointer is, with no movement of the mouse beside it (XInput 2's raw motion: 0, 0), so a camera
does not jump, and while it holds the pointer locked only once the lock ends. A press meanwhile waits for it too ("A press on an
X11 window waits for the X server", above). XWayland locks the pointer itself for a moment, and drops the place it is told, when a
program that shows no pointer yet puts it into its window, as GLFW does at its start: the place is told once more then.
`tests/x11.rs` has eighteen tests of all this, at 100 to 200 %, on two screens and on a turned one, with a program that asks as
those toolkits do; in the headless compositor I also ran a program on SDL3, one on GLFW, and Extreme Tux Racer at 800x600 on a
1280x800 screen. Not tried with a Windows game (Wine, Proton) or on the hardware backend. Known limitations: a game that asks for
full screen first, picks the resolution after, and makes its window anew at the size it is told in between runs at the screen's
own resolution (Extreme Tux Racer on SFML 3.1 does when it starts with a smaller one from its settings; picked in its menu it
works); in a game whose resolution is larger than the X screen the pointer reaches only as far as the X screen is large, not the
right and lower edge of the game's picture (XWayland keeps it there); and XWayland finds the window for a press by the X windows'
own places and sizes, where the game is as big as its resolution, not as the screen. So an X11 dialog (or another X11 window) in
front of a stretched game also takes presses on the game beside it: at 640x400 on a 1280x800 screen, one at 440,300 of 400x200
takes a press at 1100,640, which is 550,320 in the game. And a resolution larger than the screen covers part of the next screen
for X11 programs: a game at 1680x1050 on a 1280x800 screen that was used last can take a press in the first 400 pixels of the
screen to its right from an X11 program there (that press brings the program to the front, so the next ones are its own), never
from a Wayland program. A press in the very moment of the pick, before XWayland has told the compositor of it (mostly well under a
millisecond), can still go to the X11 window behind the game.

XWayland starts when the first X11 program connects
: the X11 display is bound when the compositor starts, so DISPLAY is known at once (`DISPLAY=:n` is printed
and given to the programs it starts), and nothing of XWayland runs until a program connects to it; then XWayland starts on
those sockets and accepts the program once its window manager is ready, so even a window mapped at once is managed
(`tests/x11.rs`). This needs a change to Smithay (`X11Sockets` and `XWayland::spawn_with_sockets`: the sockets bound apart
from starting XWayland), carried in our Smithay fork (below).

**Who may connect to XWayland:** my own account and, since 2026-12-22, root (YGG-223); XWayland refuses every other account's
programs. Root is let in by name, as `xhost +si:localuser:root` does, for programs that are started as root with a password:
pkexec clears the environment and, of what leads to a display, hands on DISPLAY and XAUTHORITY only, and only when the program's
polkit action says so (`org.freedesktop.policykit.exec.allow_gui`; GameConqueror's does). DISPLAY is all such a program needs, since XWayland goes by
the account and no cookie is used. This gives root nothing new, as it can read and change everything in my session anyway, with one
exception: a process that is root but shut in, in a container without accounts of its own (a user namespace) that shares the
network or the X sockets' folder with the system, or in a system service that is locked down, could not do that and gets in as
well. A Wayland program run as root still finds no display. The compositor says it on an X11 connection of its own that XWayland takes
before its window manager's and before any program's (`-initfd`, a socket only the two of them have), so it holds for the first
program too; if that fails, XWayland and its window manager start all the same and the log says why. On the same connection the
input focus is taken off whatever is under the pointer, where the X server puts it at its start: the first program was told that
this ended as if it had lost the focus itself, and a full screen GLFW program that was the first X11 program minimized itself as
it opened. `tests/x11.rs` checks XWayland's list, root's program let in as the first one and another account's refused (as root or
with subordinate accounts, else skipped), and the first program's focus. GameConqueror itself, run as root in a container with
only the variables pkexec leaves, shows its window; not tried through pkexec and its password box.

An X11 program's own icon (`_NET_WM_ICON`) shows in the
dock when no desktop entry matches its window (a Windows program through Wine, say): the compositor keeps the
best size of it as a PNG for each window class in the runtime folder's `yggdrasil-window-icons` (read on a thread of its own
when the window shows, and again when its title changes), and the panel looks there for an icon its theme does not have and
watches the folder, so the icon shows a moment after the window (`tests/x11.rs`, `tests/apps.rs`). When XWayland goes away
(it crashed or was killed), its windows go and the next X11 program starts a new one on the same display, so programs already
told DISPLAY reach it (`tests/x11.rs`), whichever of the display's two sockets the first program came
through: the abstract one, which programs on libxcb try first, or the socket file, the only one x11rb uses since its 0.14 (the
tests' own programs). The compositor watches both until a program connects, then leaves both to XWayland, so the display can be bound again
(`tests/x11.rs`, `tests/dnd.rs`). A paste or a drop still being handed over when it goes ends with it:
the clipboard or the middle-click selection in either direction, and a drop's data. A Wayland program writing into its pipe
finds it closed (EPIPE); one reading gets what was already in the pipe, then its end; one whose drop on an X11 window was not
finished yet is told the drop was cancelled. This holds also when the compositor was busy and an X11 program had asked for the
same paste again. The compositor goes on, and the next X11 program starts XWayland again (`tests/dnd.rs`). Before, the
compositor ended as soon as such a pipe became ready: Smithay's window manager kept each transfer as an event source of its
own, and its handler asked for the window manager that was gone. A drop's dragging program also waited for an end that never
came. The fix is in our Smithay fork (below). The X11 display has XSETTINGS (kept by Smithay's
window manager, fed by the compositor): GTK programs under X11 get their DPI (Xft/DPI, matching Xft.dpi), the pointer's theme and size, and GTK's theme,
icon theme, font and font settings from GTK's settings.ini, and follow a change at once (a new pointer theme, or settings.ini
rewritten by ygg-theme or Settings, seen a moment after it is written: the compositor watches its config files; `tests/x11.rs`).

An X11 window that draws its own shadow inside its X window (GTK and Chromium do once the window manager says it reads
`_GTK_FRAME_EXTENTS`, as Smithay's does on its main branch) is placed as any X11 window, and the compositor keeps the part
inside the shadow as the window, as a Wayland window's geometry: it is listed, drawn, clicked and maximized as that part,
and when the shadow goes or comes back (maximized, restored) the window keeps its place and size and its X window is placed
around it. Its surface takes clicks only 10 of the program's own (X) pixels out into the shadow, where GTK keeps its resize
border (GTK 3 takes clicks 10 X pixels out, GTK 4 12). X11 programs draw at XWayland's scale (above), so the band is 10
pixels divided by that scale in logical pixels: 8 at 125 %, 5 at 200 %. A click further out reaches what is behind, as the
program's X input shape says, which XWayland does not pass on (`tests/x11.rs`, also at 125 %). When the compositor draws the
window's controls, its own grips take the edge of the shadow. A shadow is not believed when one side is wider than 256 logical pixels
(a program may write any number there; our Smithay fork reads each side as 0 to 65535), or when it leaves nothing of the X
window: left and right, or top and bottom, together as wide as the X window or wider (60 on each side of a 100x100 X window,
say). The window is then all of its X window for everything: placed, listed, drawn, clicked (the compositor's controls and
grips go around all of it), shown in the window switcher and copied (the dock's preview). The shadow is judged against the X
window as it is when the window is placed (shown, moved, resized, maximized, tiled, its shadow changed, the scale changed),
and again when the program resizes its X window itself: the window keeps its place, and its X window is placed around it with
the shadow judged then. The compositor has one geometry per window (`state::window_geometry`): Smithay's for a Wayland
window; for an X11 window, its picture less the shadow it was placed with (`state::placed_shadow`), which is also its place in
the window list. Smithay's own X11 geometry (the picture less the program's whole `_GTK_FRAME_EXTENTS`) is used only inside
Smithay's `Space`, to work out which outputs a window is on (`tests/x11.rs`). Known limitations: for a window whose shadow is
not believed, Smithay's `Space` may count it on no output or the wrong one: its frame callbacks, and with several screens the output column of the control
socket's `clients` and the focused screen of `screens`, then go by that screen, or by the main one when there is none; and a shadow
that did not fit the X window when the window was shown is believed once the window is placed in an X window big enough for
it (maximized, then restored): its X window then goes around the window, which looks the same.

**Drag and drop** works between Wayland programs (wl_data_device) and between X11 and Wayland programs, both ways (since
2026-11-24, with Smithay main's XDND). Only the program whose window the button or finger went down on may turn that press
into a drag: Smithay checks only the drag's serial, and every program can learn the serials. A program that asks with another
program's press or finger, or with the compositor's own Super+drag or grip, is told its drag is cancelled, and nothing else
changes: no closed hand, and the press, the finger or the move goes on. So is one that asks with its own finger after that
finger lifted while another is still down (Smithay keeps the first finger's serial until every finger is up): no icon, and the
next finger reaches the window under it. This check is the compositor's own (`dnd_requested`,
not in our Smithay fork); an X11 program's drag is checked by the fork's first XDND fix (below). A drag made with the button
turns the pointer into a closed hand and draws the drag's icon under the pointer; one made with a finger draws its icon under
that finger and leaves the pointer as it is. The mouse and a finger can each drag at once, each with its
own look. A drag's look lasts exactly as long as that drag: it ends when the drag is dropped, and when it ends without a drop
(a touchscreen's cancel, another grab taking the button or the finger, or the dragging program going away), which Smithay
main reports through `DndGrabHandler::cancelled` without saying whose drag it was; the compositor's own grab around each drag
(`grabs::DragGrab`) says whose, so only that one's look ends. Nothing else ends it: a finger's drag keeps its icon under the
finger while the mouse moves, and the mouse's drag its closed hand while a finger's drag ends (`tests/dnd.rs`). A Wayland
program's drag over an X11 window is told to it in XDND by Smithay's window manager, which asks
the Wayland program for the data when the X11 one does; while an X11 program drags, the window manager covers the screen with
a window of its own that takes XDND and stands in for the Wayland windows, and steps aside over X11 windows, so two X11
programs still speak XDND to each other. An X11 program's drag icon under the pointer is passed over while a button is held
(only then can a drag go on, so X11 menus take the pointer again after a drag was given up), and XWayland going away in the
middle of a drag ends only its own part: a Wayland program's drag goes on to the Wayland windows, and a Wayland program whose drop on an X11 window was not finished yet is told the drop was cancelled (`tests/dnd.rs`).
A drag made with a finger goes the same way: a Wayland program's, onto a Wayland or an X11 window, dropped where the finger
lifts. An X11 program hears a finger as the pointer and its left button (XWayland emulates them for programs that do not
take touch themselves), so it starts a drag with one as with a mouse (`tests/dnd.rs`).
Smithay main's drag and drop needed three fixes, carried in our fork: only a drag started on XWayland's surfaces can become
an X11 program's drag (so an X11 program can no longer take over a press on a Wayland window, or the compositor's own move or
resize; X11 programs are not told apart there, so one can still take over a press on another's window), a drop target that
goes away ends the drag for good, and a drag the X11 program gave up ends with the button. A fourth fix in the fork ends
XWayland's transfers with its X connection (above): when it closes, the window manager's clipboard, middle-click selection
and XdndSelection transfers end before the compositor lets the window manager go; a stale transfer replaced by a new request
is removed before it is answered, so a failed answer can no longer leave its pipe watched; and a drop on an X11 window that
was not finished yet is cancelled (`tests/dnd.rs`). A fifth cancels a drop on an X11 window that has not finished it
(XdndFinished) 10 s after the drop: before, an X11 program that hung after taking a drop left the dragging program waiting,
and stopped every X11 program's drag, until it ended. A sixth passes a finger's lift on to XWayland when an X11 program drags
with a finger: before, that drag never dropped, and XWayland kept the finger, and the pointer's left button, down
(`tests/dnd.rs`). A seventh keeps a Wayland program's drag from every X11 program until its drop: X11 cannot
tell which program asks for the data, so the window manager gives it only once it has told the X11 window under the drag of a
drop that window accepted (XdndDrop, its last answer, XdndStatus, taking the drag), and only until that window finishes or the
drop ends (at most the 10 s). Before that, and for a drop the window refused (before the button was let go, or in its answer
to where the pointer last moved), every X11 program asking is refused the data, the target too; the drag's types are still
told. So no X11 program can read what a Wayland program drags across an X11 window on its way somewhere else. X11 programs
that read a drag's data on the drop, as GTK, Qt and SDL programs do, take a Wayland program's drop as before; those that read
it before the drop and not again (Wine, and Chromium, Electron and CEF programs on X11) get no data, so a Wayland program's
drop on them does nothing (`tests/dnd.rs`). Known limitation: during an accepted drop, from XdndDrop until the target finishes
(at most the 10 s), any X11 program that asks is given the data too, since X11 cannot tell it from the target.

**Our Smithay fork** (github.com/Artifex-Technologies/smithay-yggdrasil, branch yggdrasil/smithay-main, pinned by commit in
packages/compositor/Cargo.toml): Smithay's main branch (followed; at 907cdaa7, merged in)
with twenty-six commits of ours, each listed in that file's comment: all for something the compositor's own code cannot do well,
but one that only formats a line. Among them, they bind the X11 sockets apart from
starting XWayland (XWayland on the first X11 program, above); fix two X11 window manager bugs (close, and the events dropped
after setting the primary screen: "Tried by hand", above); clamp a layer surface's size at i32::MAX and `_GTK_FRAME_EXTENTS`
at what an X window can hold (a program's huge values ended a debug build: a negative size, an overflow in
`X11Surface::geometry`; `tests/hostile.rs`, `tests/x11.rs`); fix the three drag and drop bugs above; end the window
manager's transfers, and a drop not finished yet, when XWayland's X connection closes; cancel a drop an X11 program has not
finished 10 s after it; pass a finger's lift on to XWayland during an X11 program's drag; and give a Wayland program's drag's
data to X11 programs only from a drop an X11 window accepted until the drop ends; and cancel, for the dragging program, a
drop an X11 program says it did not take (XDND 5's XdndFinished with its accept bit clear: told finished, a program moving
its data would delete it though it arrived nowhere); and keep a drop waiting on an X11 program when a second drag at the
same time (a finger's and the mouse's) leaves an X11 window, so that its 10 s still end it (all above; `tests/dnd.rs`); and
have the X11 window manager claim WM_S0, which lets XWayland accept X11 programs, only after its setup: before, under load,
a program waiting for XWayland started on demand could map a window before the root's windows were redirected, and XWayland
then never sent that window's picture (a menu that never drew in `tests/x11.rs`, now and then in CI); and hold XWayland's
commits of an X11 window (`_XWAYLAND_ALLOW_COMMITS`) while the window manager resizes its frame and then the window itself:
before, when a program had picked a smaller resolution than the screen's, which XWayland emulates by stretching the window,
and its window was then made smaller, XWayland could show the already smaller frame as if it still had the old size, a protocol
error that disconnected it and closed every X11 program (`tests/x11.rs`); and give a full screen X11 window the size of the
resolution its program picked, which XWayland needs to stretch it, tell XWayland the pointer's place in it right as the pointer
comes in, and tell the compositor when XWayland works with a new stretch; and tell it that this is still to come, for a press that
has to wait, notice the end of a stretch in any case, and ask for the resolution without waiting for the answer, so that a program
that changes it all the time does not hold up the desktop (all above; `tests/x11.rs`); and keep the X server's stacking order as
the compositor draws, with the windows out of sight passed over, and the window manager's two lists of the windows it manages
(`_NET_CLIENT_LIST`, `_NET_CLIENT_LIST_STACKING`) without menus and in that order, and take the place of a menu that was made one
only after its window, also one that was shown as a window before, and tell when a program restacked its menu ("The X server has
the same order", above; `tests/x11.rs`). The rest of
what our fork of Smithay 0.7 carried is Smithay main's own: a new X11 window's first place and size at fractional scales; the
session lock's checks (a program refused as a second locker can neither unlock the session nor show its lock screen in place
of the real one, which would get the password; the compositor keeps its own check of which lock's surfaces it shows:
docs/LOCKSCREEN.md); and the checks of what programs send (a region of negative size ended a debug build; negative size hints
and window geometry of no size are protocol errors), with `tests/hostile.rs`: programs sending what the protocols forbid,
which the compositor must survive.

To try it: `yggdrasil-compositor --run xterm` (typing, its menus on Ctrl+click, moving, the window controls), then Steam
(`--run steam`: its menus, the clipboard both ways with a Wayland program, minimize and restore from the dock), then a Proton
game full screen (no see-through patches, keys and mouse reach it). `YGGDRASIL_COMPOSITOR_DEBUG=1` also shows XWayland's own messages.

Known limitations: resize, maximize, full screen and minimize,
a full screen window covering the top bar and dock, GPU clients (linux-dmabuf), idle inhibit, primary selection, cursor
shapes and xdg-activation are built but not tried by hand. X11 programs were tried by hand on Smithay 0.7 (xterm,
glxgears, Steam and two games, 2026-11-05, above); on Smithay main only xterm and glxgears have been, in the test
machine, not Steam or a game. It has four workspaces, and up to nine
when more are used (other programs see, switch and add them through `ext-workspace`; the panel follows them through yggdrasil-wm). On the hardware
backend, hotplug has not been tried on real hardware; explicit sync for NVIDIA is built and checked nested on an RTX 2080 Ti
but not on the hardware backend, and a machine with two GPUs picks the one with the screens (not tried on two cards);
VRR (while a full screen window covers the screen, paced by its frames and not by the pointer or the panels, and the screen kept above its lowest rate while the game stands still) is built but not seen with a game;
direct scanout of a full screen
window (its buffer on the primary plane, offered only while the compositor draws it exactly as the program made it: not while
it is stretched, faded, rounded or cut) is built and unit-tested, but has not been seen on a real GPU yet
(packages/compositor/README.md, "Games on the hardware backend"); tearing for a full screen game that asks
(wp_tearing_control_v1, asynchronous page flips from Smithay's pull requests #1948 and #1949 in our fork) is built and tested
headless, for frames that go to the screen directly only, but not seen on a GPU yet. Screen sharing through the portal (ScreenCast:
yggdrasil-portal, the share picker and yggdrasil-screencast, packages/screencast) is built and tested headless, whole screens in
shared memory, but not tried with a browser or OBS; screenshots and picked colours through the portal (the same backend)
are tested headless but not tried with a program by hand. It is developed in a virtual machine, never on the live session, and the
headless tests run in CI the whole time.

Debugging: `YGGDRASIL_COMPOSITOR_DEBUG=1` prints pointer positions, button presses and move requests. To drive it from a script, move the host pointer
with `ydotool` in small steps (the host accelerates movement by about 1.7x) and read the positions it prints.

## Color filters

Settings > Accessibility's colour filters are done by
this compositor (`packages/compositor/src/filter.rs`): greyscale, protanopia, deuteranopia and tritanopia, chosen in Settings
(panel.conf's `color_filter`, which the compositor reads as the file is written, so a choice shows at once and again after a
sign-in). Every step of the old shaders was linear (colour to the eye's cone responses, the missing cone made from the other
two, back to colour, what was lost moved into channels the person tells apart), so each filter is one 3x3 matrix; a unit test
holds the matrices to the old shaders' steps on sample colours.

A filter mixes colours (grey is all three; the colour-blind ones move red into green and blue), which the CRTC's gamma table,
where Night Light's tint went, cannot do: it scales each colour by itself. So I decided on this, in this order:
- **The GPU's own colour matrix** (the CRTC's KMS `CTM` property) wherever the screen's CRTC has one and the screen is drawn with
  OpenGL ES. It costs nothing to draw and keeps direct scanout, because the display hardware applies it as it scans the picture
  out. Night Light moves into it too, one matrix: the filter first and then the tint (a warm grey at night, not the grey of a
  warm picture), and the gamma table stays straight. I chose one matrix over the filter in the CTM and the tint in the gamma table
  because the kernel's legacy gamma call, which Night Light uses, clears the CTM on atomic drivers: the two would have to be
  set in a fixed order every time either changed. One matrix is one call, it is exact for any tint (the gamma table holds only
  the scale of each colour), and a session ending clears it as it clears the gamma table. The numbers go to the kernel as
  S31.32 sign-magnitude fixed point (not two's complement), unit-tested. A CTM the driver refuses (a number out of its range)
  is not tried again on that screen: it goes the second way from then on, and the log says so. Each screen's line at its
  set-up says which way it goes. `YGGDRASIL_COMPOSITOR_CTM=0` leaves the CTM alone, to compare the two ways with a restart.
- **A shader pass** where the CRTC has none (and nested, and headless with OpenGL ES): the screen is drawn into a picture of
  its own on the GPU (the size of the screen: 8 MB at 1920x1080 while a filter is on, freed when it goes off), and that picture
  through the filter's shader onto the screen; only what changed is drawn, both times. Night Light stays in the gamma table,
  which scales what the shader made: the same matrix as above. **While a filter is on and the screen has no CTM, no window goes
  to that screen directly (direct scanout ends)**: a full screen game is copied through the pass every frame, and the log's
  reason says the filter. The pointer is not filtered this way (it stays on its own plane, or is drawn over the picture).
- **Nothing in software drawing** (pixman: Safe Mode, a machine without OpenGL ES), Settings says so under the filters. Safe
  Mode is for getting a broken desktop back, so it does not use the CTM either.

Screen copies (grim, the portal, Sunshine) are drawn again from the windows, so they carry neither the filter nor Night Light.

Proof: unit tests (the matrices, the CTM's encoding, where the tint and the filter go, and the shader pass on Mesa's software
OpenGL ES: four colours through each filter read back as the matrix makes them, only what changed drawn again, the picture
freed with the filter off); `tests/outputs.rs` `a_colour_filter_draws_every_screen_through_its_matrix_at_once` (headless with
OpenGL ES, two screens and a third plugged in: a filtered pixel on each, greyscale from the file at the start, protanopia and
off the moment the file changes, nothing drawn while nothing changes). In the test machine (virgl, which has no CTM, so the
shader way): the whole screen grey with greyscale (Settings' purple accent 124,84,214 became 102,102,102), the
accent 124,104,239 with protanopia, as the matrices make them, each the moment the file was written; idle 0.00 ms of CPU in 20 s
with the filter on and off; with software drawing (`YGGDRASIL_COMPOSITOR_RENDERER=pixman`) the colours as they are and the
log line saying no filter. The CTM way has not been seen on a real GPU yet.

Its cost, headless (release build, 1920x1080 with a bar, a dock and three windows, `tests/look.rs filter_cost`, two runs of three
rounds each, alternating; llvmpipe draws on the CPU, so these are the most a GPU's pass could cost, and the headless backend reads
every changed frame back, with or without the filter): an 800x600 window drawn anew took 80.7-84.1 ms of CPU a frame with no
filter and 86.8-89.1 ms with greyscale, across llvmpipe's 16 threads on this PC; with llvmpipe on one thread (`LP_NUM_THREADS=0`) 17.9-18.4
against 22.3-22.7 ms, about 4.4 ms more for the pass. Idle with the filter on: 0 µs of CPU in 5 s, nothing drawn.

## Lightness (a rule for all of Yggdrasil)
Yggdrasil must stay as light and quick as the features allow, on any machine, including old and small ones. For the compositor that means: nothing is drawn while
nothing changes (a frame is drawn only after a program committed a picture, input arrived or a setting changed, and a frame with no change is not even sent on);
no polling (the config files are watched with inotify and read only when one of them changes, a tenth of a second after the last change, with a timer only for that tenth); pictures such as the window controls and the switcher are drawn once and kept until what they show changes.
What that comes to, measured with release builds, is in one table in
[packages/compositor/README.md](../packages/compositor/README.md#the-hardware-backend) ("Lightness"): at rest at most 0.002 % of a core
on a screen and no wake-up at all headless, 64 MB of memory with OpenGL ES and 22 MB when drawn in software. To measure again:
`drm-vm.sh measure` in the test machine and `cargo test --release --test look -- --ignored --nocapture idle_cost`
(with `YGGDRASIL_MEASURE_ANIMATIONS=1` also a window that opens and closes).
An animation draws one frame a refresh and sleeps in between. A headless compositor did not from 2026-12-16 to 2026-12-31 (YGG-336): it
went round and round until the next vblank, a whole core for as long as anything moved. The screens of a real computer never had this.
XWayland starts with the first X11 program, so without one it costs nothing.
A program's window shows its first picture 0.12 to 0.15 s after its start (Calculator 117 ms, Settings 126 ms, Minos 131 ms, Agora
145 ms; headless, Mesa drawing on the processor, shaders compiled at an earlier start). The very first start compiles them and takes
0.22 to 0.31 s. To measure again: the test `start_times` in `tests/look.rs`.
How it is built (YGG-89): opt-level 2 and thin LTO, since more of either made nothing measurably quicker. Eight rounds in turn of
`idle_cost`, headless, drawn on the processor; the median of a frame with an 800x600 window, and the lowest and the highest round:

| opt-level, LTO, units | a frame | this program | the panel | building them, in turn |
|---|---|---|---|---|
| 2, thin, 16 (as it is) | 0.93 ms (0.77 to 1.17) | 17.0 MB | 15.1 MB | 98 s and 100 s |
| 3, thin, 16 | 1.03 ms (0.78 to 1.79) | 16.8 MB | 15.2 MB | 104 s and 116 s |
| 2, fat, 1 | 0.86 ms (0.74 to 1.61) | 14.1 MB | 11.9 MB | 207 s and 178 s |
| 3, fat, 1 | 0.85 ms (0.74 to 1.56) | 14.7 MB | 12.3 MB | 200 s and 210 s |

At rest each takes nothing, and the memory is the same within 0.1 MB. The rounds of one build lie further apart than the builds do.
Fat LTO would make the two programs 6 MB smaller and their build twice as long.
The config files are watched, not looked at now and then (`packages/compositor/src/configs.rs`): a change to one of them is in force a
moment later (below), and nothing wakes the compositor while none changes (`tests/headless.rs`).
A file saved in steps (YGG-138): Vim and Emacs save by renaming the file to a backup, then making, writing and
closing a new one, and the watch read a file the moment it changed, so a save stalled for a millisecond or two was read while
the file was missing or half written: monitors.lua read while it was missing set the screens to their own size, pulled the
pointer onto them and set them back once the file was written (headless, 2 ms between the steps). Now the files are read once
the changes have rested for a tenth of a second (`SETTLE` in `packages/compositor/src/configs.rs`): a timer started by the
first change of a burst, its end moved by each further one, gone once the files are read. The steps of a save leave the file
missing or half written for well under a millisecond, about a millisecond on a busy machine, so a tenth of a second covers
them with room to spare and is still as good as at once after a save; Settings does not wait for it, it asks for `reload`
once it has written a file. A file that had something in it when it was last read and is missing or empty when the wait ends
gets one more tenth, as a save in steps passes through both: back by then, it is read as it is; still missing or empty, it is
read so. A file removed for good is therefore in force 0.2 s later, as any other change, and not only on `reload`: removing a
file is a way to go back to the defaults. `tests/headless.rs` saves monitors.lua and input.conf in steps ten times each (2 ms
between the steps, the backup removed after): each save sets the screens once, as they were, the pointer staying where only
the file's screen reaches, and tells programs the key repeat once, the file's, and the compositor is asleep again after (the
build before: the screens set twice a save and the pointer pulled to 1599,599; the default key repeat told first).
The panel's window zones and the mouse's left button (`packages/panel/src/zones.rs`, docs/ZONES.md): with zones off the mouse is not
even open, and a held button wakes the panel no more than rest does. With zones on and the button held, the panel looks for a drag every
60 ms. While a drag has the sheet of zones open it asks the compositor for the pointer every 30 ms, and draws only when the pointer goes
to another zone. The drop comes with the button's own event. `tests/apps.rs` holds the
drag, the drop, the pointer moving within a zone and a held button with zones off to this.
Settings > Power's root services (tune, casefan, gpufan) are Rust (docs/APPS_SETTINGS.md): about 2.8 MB each on
their own, plus about 26 MB while libnvidia-ml is initialised (the NVIDIA driver's own cost, the same in any language), and tune
reads /dev/kmsg instead of keeping a journalctl child (about 46 MB).

What stays in memory, and what bounds it (YGG-88). Rust keeps memory from being corrupted, not from being kept: a
list that only grows is a leak all the same. On the laptop on 2026-11-20 the panel went from 163 to 174 MB resident in 9 minutes.
Every list, map and cache that lives as long as the compositor or
the panel is below, with what bounds it or clears it; `tests/churn.rs` holds both to it under load ("Under churn", below).

The compositor:
- Cleared when its window goes (`window_gone`, `src/state.rs`, for a Wayland window, an X11 window hidden or destroyed, and every
  X11 window when XWayland ends): its handles in the dock's window list (wlr-foreign-toplevel) and in the standard one
  (ext-foreign-toplevel-list), its capture sessions, its title bar, corners and decorations, its place in the focus order, its card
  in the switcher, its saved size, and its place in the lists of windows snapped, floating, tiled, peeked at, parked on another
  desktop, minimized and not yet placed. Also (YGG-88) a window that went before its first picture (it stayed in the list of
  windows to place), and an X11 window destroyed without being hidden first (its surface was not passed on, so nothing kept by
  surface went).
- Cleared when its program goes: the window lists of the dock and the notch (wlr-foreign-toplevel managers and handles) and the
  desktops' (ext-workspace): a panel that ended without saying stop (a crash, a restart) stayed listed and was told of every change,
  one more for every restart, until YGG-88; screen and window copies (capture sessions and frames, wlr-screencopy frames), output
  management and power, the colour transform. The note of a program's first copy of a screen (wlr-screencopy) is let go when a new
  one comes: every screenshot left one for good (YGG-88).
- Cleared with its surface: a surface that keeps the screen awake (idle-inhibit). A program that ended without letting go (a video
  player that crashed or was killed) kept the screen awake for the rest of the session, as Smithay tells only of an inhibitor
  destroyed on request (YGG-88; `tests/behaviour.rs` ends such a program and the screen goes idle).
- Cleared when its screen goes: the lock surfaces (one a screen), the screens switched off, the screens' heads and the ones
  leaving, the hardware backend's screens, devices and connectors settling; a screen's capture sessions stop.
- Bounded: the border and shadow pictures, one set a scale (a screen's scale times the magnifier's zoom), the 8 used last (YGG-88:
  every zoom ever used stayed, and `yggdrasil-wm zoom` takes any number from 1 to 8); the corners' masks (one a radius in pixels, a
  few kB each); the pointer's pictures (the shapes of the theme in use, at the sizes in use); the X11 windows left alone (64 ids);
  the closing windows' pictures (while they shrink away); the switcher's cards and icons (while it is open); the keys held, the
  touch points and the queued key actions; the lists read from the config files.
- Nothing for a minimized window's picture (the dock's window list shows it): its surface keeps the program's
  last buffer until the program commits another, shown or not, as every surface does (Smithay's renderer state, and on the GPU
  the texture made from it), and a copy draws the window on its own from that; a session's first copy is made at once, so it
  never waits for a frame that a window out of sight does not draw. The buffer goes as it always did, with the next commit or
  with the surface. Measured headless (debug build, a 1280x720 window, the least of five readings, two runs): 44.6-44.8 MB
  resident shown and the same minimized (+0 kB), +0 kB after 30 pictures of it minimized and +4-8 kB after 20 more restores
  and minimizes with a picture each; the window's 3.5 MB buffer (shared memory) is mapped all along, shown or minimized. A
  copy took 67 ms from asking for the session to the picture, shown or minimized alike (the panel gives a window 0.7 s).
- Kept on purpose, one a program rather than a window: the windows' places (`~/.local/state/yggdrasil/window-places`, a line a
  program) and the X11 programs' own icons (a file a window class). They grow with the programs used, not with the windows opened.
  The places and Num Lock's state are written by a thread of its own (`src/kept.rs`, YGG-464): a busy disk (an update, a big copy)
  may let a rename wait for a second and more, and the loop that draws and answers the keys never waits for it. At the end of the
  session what is not written yet gets one more second.

The panel:
- The window list: one entry a window, gone at its `closed` with its handle; the screens a window is on, each once (a screen
  entered twice would have been listed twice).
- The dock's window list's pictures: kept only while the list is open, and one that comes after it closed is dropped (YGG-88). They
  are taken on one thread for the panel's whole life (until YGG-88 a new thread every time the list opened) on one connection to the
  compositor an opening (before: a new one every second), a window at a time with 0.7 s to answer; a window that gives none is not
  asked again in that opening, a minimized one only once an opening (its last picture, dimmed under its tag: it is not drawn, so
  it does not change out of sight), and each picture is shrunk a row
  at a time from the compositor's shared memory (before: copied whole and then held again as numbers for the first pass, 2 MB and
  more a window, every second).
- Icons: drawn once for a name, a size and a colour, up to 16 MB, then the least recently used go (YGG-88: every notification's
  picture, each a file of its own, and every size and colour ever drawn stayed); all go when the icon pack or its files change.
- Wallpapers: the picture each screen shows, at its size, once, in memory shared with the compositor (YGG-586: before, a screen had
  it three times, one kept and one in each of its surface's two buffers, about 20 MB each at 3440x1440; and until YGG-88 the last
  four pictures were kept as well). How it is made: [PANEL.md](PANEL.md), "The wallpaper".
- Fylgja's wallpaper thumbnails: at most 48 besides the two pages shown; all go when the screen's scale changes.
- Notifications: at most 200, their pictures with them, and now their unread marks and their groups opened out with them too
  (YGG-88: the marks of notifications dropped as the oldest stayed, and the badge counted them).
- The rest: pop-ups at most 3; each surface's buffers at most 4, the others given back when the compositor returns them, all with
  the surface; the screens removed when they go (the bar, the dock and the wallpaper made anew); tray icons gone
  when their program leaves the session bus, their menus kept only for the icons shown; the screen reader's table replaced at each
  change; one watch a folder.

What grew, measured with `tests/churn.rs` on this PC (debug builds, a 1600x900 screen; "Under churn", below): the panel went from 41
MB at its start to 49 MB after the warm-up and to 76-82 MB 20 rounds later (1,200 windows, the dock's window list opened about 40
times), about 2 MB a round at first and then levelling off; in CI, with fewer cores, from 36 to 51 MB. glibc's own numbers, read
in a throwaway build (`mallinfo2` and `malloc_info` after every round), said what it was: the memory in use stayed at 6.8-6.9 MB
all along, and what grew was memory freed and kept by the allocator, from 11 to 40 MB, in 15 arenas of about 2.1 MB each. glibc
gives threads arenas of their own; the picture thread was a new thread for every opening of the list, and each kept the 2.1 MB of
the first pass of its last picture (an 800x600 window). A block that big stays in an arena because glibc raises the size above
which a block is mapped on its own, and given back when freed, to the largest block freed so far (up to 32 MB), and the panel
frees a picture the size of its pop-up surface, nearly the whole screen, at every redraw of the window list: about 5 MB here and
18 MB at 3440x1440, where each arena could keep twice that. `malloc_trim` gave back only 5 MB (it does not trim an arena's free
top). After the changes: 41.2 MB at the start, 42.9 MB after the warm-up and 43.1-43.3 MB from round 7 on, through 30 rounds; the
memory in use went from 6.89 to 6.95 MB (+5 kB over the last 10 rounds). The panel also fixes glibc's threshold at 1 MB when it
starts (`mallopt` in `packages/panel/src/main.rs`): a block that big is mapped on its own and given back when freed, on any
thread, whatever was freed before, so no thread keeps a big picture's room (a wallpaper decoded for Fylgja's thumbnails runs on
a thread of its own too). Measured in the same test, two runs each, alternating: 37.9 and 38.0 MB after the warm-up instead of 42.9
and 43.0 MB (the main thread's heap no longer keeps the room of the window list's surface), the growth after it the same (+0.2
and +0.3 MB against +0.3 and +0.3 MB), and the panel's CPU time over a run the same (42.9 and 43.5 s against 43.5 and 43.7 s;
debug builds, the dock and the window list drawn again at every click and rest).


## Under churn: memory and stalls

On 2026-11-20 the laptop's dock froze for about 18 s while I switched and closed windows fast, and nothing checked the
compositor's memory or its answers under such a load. `packages/compositor/tests/churn.rs` does now: CI's `compositor-churn`
job runs it on every pull request, and by hand it is the line at the top of the file (about 100 s). It runs on the headless compositor
with the panel (a session bus of its own; its PATH holds only fc-match, so a click that lands on the trash or on an app with no
window starts nothing) and with the animations on, as the desktop has them. Each round opens and closes 36 Wayland windows and
24 X11 windows through XWayland, overlapping: most live 5-95 ms, as Steam's do, the others up to 600 ms; a fifth of the Wayland
ones open a menu (xdg_popup) and close it again, one in ten is destroyed before its first picture and one in ten belongs to a
program that ends with its window (and maybe its menu) still showing; on the X11 side menus and tooltips (override-redirect),
windows hidden and shown again, and programs that end with their window showing. Meanwhile it clicks the dock icons of four
windows that stay all along (a click focuses, minimizes or goes to the next window of the app), rests on one until its window
list shows (with its window pictures), holds Alt and presses Tab, taps Alt+Tab, clicks in the middle of the screen, and
minimizes one of them, rests on its icon until its window list shows (with the minimized window's last picture) and brings it
back; the churned windows belong to those four programs and to three others whose icons come and go. A control request every 10 ms and
a small surface on the overlay layer that draws itself again at every frame callback, as a video does, watch the compositor
all along.

After three rounds of warm-up (XWayland started, the caches filled) the compositor's resident memory, open files and mappings
are the baseline. After each of the 20 rounds that follow (1,200 windows) the test waits until only the four windows are left
and the dock has its size back, then takes the least of five readings over a second, of the compositor and of the panel. It
fails when the compositor's memory grew by more than 6 MB or the panel's by more than 3 MB (YGG-88), the files or the mappings of
either by more than 8, a control request waited or a frame came more than 500 ms late, or the window list did not show within 3 s
of resting on an icon (when the dock moves under the pointer, the pointer follows the icon, as a person would).

Measured on this PC (debug builds, five runs): the memory grew by 2.2, 0.7, 2.1, 2.6 and 1.6 MB, the files and the mappings by
0-2; the longest control request waited 58-68 ms and the longest gap between frames was 79-88 ms (both in the same round of a
run: the churn is the same every time), and the window list showed 20-490 ms after the pointer came to rest (the panel waits
400 ms on purpose). In a run of 30 rounds the memory grew by 2.3-2.4 MB from round 13 on and no further. The test gives the
compositor glibc's allocator settings `mmap_threshold` and `trim_threshold` at 128 kB: by default glibc raises its threshold to
the largest block freed so far, so the closing pictures (up to 2 MB here) land in the heap once freed and stay resident, and the
memory then wobbled by up to 4.3 MB from round to round with nothing leaking.

The proof that it catches what it is for, with changes made only for the proof and never committed: every closed window kept
(a copy of it left in memory in `window_gone`, about 8 kB of state each; the programs' buffers still went) grew the compositor
by 9.7 MB over the 20 rounds, about 0.5 MB a round, and the test failed; a 700 ms sleep at every 150th window closed made a
control request wait 711 ms and a frame come 731 ms late, and the test failed. A leaked buffer or connection shows as a file or
a mapping each, so 9 of them fail it. Known limitation: a leak smaller than about 5 kB a window stays within the 6 MB.

What it found: nothing in the compositor; its memory comes back and the longest wait under this load is 60-90 ms in a debug
build. The panel's memory, printed each round and not checked then, grew from about 48 MB to 78-84 MB over the 1,380
windows, most of it in the first ten rounds: the window list's pictures, each taken on a thread of its own, left their memory
with the allocator (YGG-88, "Lightness" above). Since then the test checks the panel too (its buffers in the compositor are
checked by `packages/panel/tests/leak-stress.sh`). Measured on this PC after the change (debug builds, runs of 20 rounds): the
panel grew by 0.25, 0.26, -0.01 and 0.36 MB, by 0.22 and 0.31 MB with glibc's threshold fixed as well ("Lightness"), and by 0.25
MB over 30 rounds; its files by none and its mappings by -2 to +2; the panel before the change fails it (+28 MB). The margin of 3 MB is eight times the most measured and a tenth of the growth it is
for. Known limitation: a leak in the panel smaller than about 2.5 kB a window stays within the 3 MB.

Stalls in CI: 2 of the first 60 runs failed on a control request, both on pushes to main (883 ms in round 11 and 6.4 s in
round 19; YGG-464). In both the control requests and the frames stopped together while the machine did not stand still, so
the compositor's event loop was held. A third came on a pull request (2026-12-22): 489 ms for a control request and 506 ms
between frames, both in round 3, and unexplained, since the test then looked at the threads only after a second. 25 runs
here with its threads sampled never came near it (68 ms at most). While a control request waits over 200 ms, the test now
prints what every thread of the compositor and of its Xwayland is doing, from /proc: its state, the kernel function it waits
in, its system call and the files it waits on (a poll's are read from its memory), and for a Unix socket who holds the other
end (`ss`, iproute2). The test started the compositor, so Yama's ptrace_scope 1 lets it read these. The next stall in CI
says where the loop waits. The suspect is Smithay's X11 window manager, which asks XWayland and waits for the reply on the
event loop, but nothing confirms it yet.

Minimized windows' pictures: with the step that minimizes a resident, opens its window list and brings it back
(12 times a run), the panel that pictures minimized windows grew by 0.23 and 0.17 MB and the compositor by 0.03 and 0.23 MB
(files +1 and +2, mappings +1 and +2); the panel before, which left them out, by 0.55 MB and the compositor by 0.35 MB in the
same churn (debug builds, runs of 20 rounds, alternating).


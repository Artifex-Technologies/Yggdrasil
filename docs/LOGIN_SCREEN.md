# Login screen (replaced SDDM)

**Status 2026-11-29:** this is the login screen on the owner's PC: greetd is enabled and starts `yggdrasil-greeter` in cage, the
session it starts is `yggdrasil-compositor` (the login entry "Yggdrasil": the desktop on its own compositor), and SDDM is not
installed (KDE is gone since 2026-10-24).

`yggdrasil-greeter` (built from `packages/lock`, next to the lock screen) draws the login screen with the same designs as the lock
screen (Split by default). It talks to **greetd**, which runs PAM and starts the session; the greeter only passes along what was typed.

- Shown: the account's name and picture (AccountsService icon, else its initials in the accent colour), a password field, the
  clock, and the power buttons bottom right (below).
- Keys: type the password and press Enter; **Down** and **Up** switch account (only while nothing is typed); **Tab** and
  **Shift+Tab** move between the password field and the power buttons; Escape takes a question back, then clears.
- After a wrong password nothing is revealed beyond "Wrong password"; from the fourth in a row the screen makes you wait (2 s doubling to 60 s).
- Settings: `/etc/yggdrasil/greeter.conf` (`design`, `session`, `wallpaper`). `session` names a file in `/usr/share/wayland-sessions`
  (e.g. `yggdrasil-compositor`); F2 on the login screen picks another when more are installed. The greeter starts its `Exec` and gives greetd the session's environment (`XDG_SESSION_TYPE=wayland`,
  `XDG_CURRENT_DESKTOP` and `XDG_SESSION_DESKTOP` from `DesktopNames`), as SDDM does.
- Accounts listed: user ids 1000 and up with a real shell.
- A second question from PAM (a changed-password prompt, a second factor) is refused with a message; use a terminal for those.

## Power buttons and the default picture (2026-12-02, YGG-34)

- **Suspend** (only when the machine can), **Restart** and **Shut down**, bottom right on the main display (the other screens
  stay black). A click, or Enter or Space on one reached with Tab, asks once: the button turns to the accent colour and reads
  "Shut down now?", and the line under the field says how to answer. The same button again (a click, or Enter) does it;
  Escape, typing, a click elsewhere or ten seconds without an answer take the question back. A second click within 0.4 s
  is a double-click, not an answer.
- **Only logind does it** (`packages/lock/src/power.rs`): the greeter asks logind on the system bus which of the three this
  machine offers (`CanSuspend`, `CanReboot`, `CanPowerOff`: "yes" or "challenge" shows the button, "no" or "na" hides it) and
  calls `Suspend`, `Reboot` or `PowerOff` with `interactive` false. No command is started and nothing read from a file
  decides what runs. The greeter runs in greetd's greeter session, the active session on the seat, and on Arch polkit's
  defaults let the active session do all three (`org.freedesktop.login1.power-off`, `-multiple-sessions`, `reboot`,
  `suspend`: `allow_active` yes); logind refuses when a program holds a "block" inhibitor (that needs an administrator:
  `power-off-ignore-inhibit`) or when a local polkit rule says no. Then the line under the field reads "Shut down was
  refused" (or Restart, Suspend), and nothing else happens. Without logind on the bus there are no buttons.
- **Screen readers** get them as buttons with their labels (the question while one asks), the reader's focus on the one the
  keyboard is on, and a reader's click does what a pointer's click does; the window is "Sign in", and the question, a
  refusal and "Wrong password" are read out (`packages/lock/src/a11y.rs`, shared with the lock screen).
- **An account without a picture** gets the first letters of the first and last word of its full name (the comment in
  /etc/passwd; "Example User": EU), else the first letter of the account's name, in white on a circle in the accent
  colour; when neither name has a letter or digit, a plain person, head and shoulders. The lock screen draws the same.
  Pictures themselves did not show before this (the circle was cut with a mask of another size than the screen, which
  tiny-skia refuses, so nothing was drawn); they do now, cut from the middle of the picture.
- Tests: `power.rs` (the question and its answer, the double-click, Escape and the ten seconds, what logind's answers
  show), `design.rs` (the initials; the initials, the person and a picture drawn where Split puts them), `a11y.rs` (the
  buttons in the tree, the focus, a reader's click), and `tests/greeter_screens.rs` with the test build (`--features
  test-auth`): in cage on three screens, the buttons drawn in the main display's corner and nowhere else, the accent circle
  and the initial, Tab Tab Tab and Enter turning Shut down into its question with nothing done, and a second Enter reaching
  the stand-in. The test build never talks to logind: `YGGDRASIL_GREETER_TEST_POWER=FILE` writes the action asked for to
  FILE instead (`YGGDRASIL_GREETER_TEST_CAN` names what it offers), and `YGGDRASIL_GREETER_TEST_KEYS` types keys (`\t` Tab,
  `\n` Enter) one every half second. The greeters in the test have the test's own runtime and home folders and bus
  addresses that lead nowhere. CI runs it in the `compositor-headless` job.

## Several screens (2026-11-13)

The sign-in (clock, account, password) is on the **main display** only; every other screen is plain black, in the same frame.

- Why it was at the far right: cage (`-m extend`, its default) puts all screens side by side and makes the one full-screen
  window as big as all of them together. The greeter drew one picture over that whole space, and the Split design puts its
  sign-in panel at the right edge, so it landed on the rightmost screen.
- Now the window is black (one black pixel stretched over it, wp_single_pixel_buffer + wp_viewporter; no memory) and the sign-in
  is a subsurface of its own, the main display's size, placed over that screen (`packages/lock/src/screens.rs`). The places
  come from xdg-output, the names, makers and models from wl_output; screens plugged in or out while it is up are followed.
  A compositor that keeps the window on one screen gets the sign-in over the whole window, as before.
- No screen is switched off: black only. Turning outputs off is what crashed Hyprland on NVIDIA (a flip timeout), and cage
  has no output-power protocol; switching one off through wlr-output-management would be a full modeset at the login screen.
- **Which screen is main** is the latest sign-in's choice in Settings > Displays. The greeter runs as `greeter` and cannot read
  home folders, so the panel hands the choice over at each sign-in and whenever it changes: `pkexec
  /usr/lib/yggdrasil/greeter-display MAKE MODEL CONNECTOR` (polkit action `org.yggdrasil.greeter.main-display`: yes without a
  password for an account signed in at this computer, no for anyone else, so it never asks; only run when the copy differs).
  The helper checks the values and writes `/var/lib/yggdrasil/greeter/display.conf` (root's, 0644; the folder 0755): the
  monitor's maker, model and connector, nothing else (no serial, nothing about the account). A sign-in without a choice
  leaves the file as it is. Without the file, or when the chosen monitor is not connected, the top-left screen is main, as
  for the panel.
- The greeter treats the file as untrusted: read without following links, only when root owns it and nobody else can write
  it, at most 1 KiB, every line a comment or one of the three keys once, with names of 1 to 64 printable characters and a
  connector of letters, digits and `-`. Anything else and the whole file is ignored (`yggdrasil_conf::display::parse_system`).
- The screens are not moved to the places in monitors.lua at the login screen: with all but the main one black nothing shows
  where they are (the greeter takes no pointer), and placing them would be an output configuration (a commit to the graphics
  driver) at the login screen, the kind of change avoided on NVIDIA.
- Tests: the main screen from made-up screen lists (no choice, a choice, a choice not connected, odd places), the copy's
  parser with hostile input, the helper's writing, and `packages/lock/tests/greeter_screens.rs`: the greeter in cage with
  three headless screens, pixels checked (sign-in on exactly one screen, the others all black), in CI too.

## Status (2026-10-23)
- **Run with the real greetd** on this machine (a test instance on VT 8, greetd 0.10.3, cage 0.3.1): greetd opened the greeter's PAM
  session for the `greeter` account, cage and the greeter started and stayed up. Note: greetd switches to its terminal by itself
  (`switch = true` is its default), so a test instance takes the screen. Signing in through it, and the switch itself, are a step
  in the owner's to-do script (with `back-to-sddm.sh` as the way back). It was done: greetd is the login manager now and SDDM has been
  removed with KDE, so that way back no longer applies.

## Status (2026-10-18)
- Built and **tested in a nested Hyprland window with a stand-in greetd** (a Python server speaking the same protocol): a wrong password
  shows "Wrong password" and cancels the session; the right password sends `start_session` with the configured command and the greeter
  exits 0. The protocol part (`greetd.rs`) has unit tests (right password, wrong password, info messages, a second question, a dead connection).
- **Not tested with the real greetd**, and not enabled here: SDDM was still the login manager on this machine then. The files are ready:
  `/etc/greetd/config.toml` (starts `cage -s -- yggdrasil-greeter` as the `greeter` user), `/etc/pam.d/greetd` (the keyring unlocks at
  sign-in like with SDDM) and `/etc/labyrinth/greeter.conf` (now `/etc/yggdrasil/greeter.conf`).
- To try it in a virtual machine (Limbo): `pacman -S greetd cage`, `systemctl disable sddm`, `systemctl enable greetd`, restart.
  A way back: `systemctl disable greetd; systemctl enable sddm` from a text console (Ctrl+Alt+F3).
- Known limitations: no on-screen keyboard, and none of the accessibility settings of [ACCESSIBILITY.md](ACCESSIBILITY.md)
  (the power buttons and the picture for accounts without one came on 2026-12-02, above).

# Login screen

greetd starts `yggdrasil-greeter` in cage, and the session it starts is the login entry "Yggdrasil"
(`/usr/bin/yggdrasil-compositor-session`: the desktop on its own compositor). The operating system ships greetd's settings
(Labyrinth OS and LykanOS: `/etc/greetd/config.toml`, which runs `/usr/lib/yggdrasil/greeter-cage` as the `greeter` user; that
starts `cage -s -- /usr/bin/yggdrasil-greeter` with the system's keyboard layout, below).

`yggdrasil-greeter` (built from `packages/lock`, next to the lock screen) draws the login screen with the same designs as the lock
screen (Split by default). It talks to **greetd**, which runs PAM and starts the session; the greeter only passes along what was typed.

- Shown: the account's name and picture (AccountsService icon, else its initials in the accent colour), a password field, the
  clock, and the power buttons bottom right (below).
- Keys: type the password and press Enter; **Down** and **Up** switch account (only while nothing is typed; by touch, the
  account drop-down, below); **Tab** and
  **Shift+Tab** move between the password field and the power buttons; Escape takes a question back, then clears.
- After a wrong password nothing is revealed beyond "Wrong password"; from the fourth in a row the screen makes you wait (2 s doubling to 60 s).
- Settings: `/etc/yggdrasil/greeter.conf` (`design`, `session`, `wallpaper`, `numlock`). `session` names a file in `/usr/share/wayland-sessions`
  (e.g. `yggdrasil-compositor`); F2 on the login screen picks another when more are installed (by touch, the session
  drop-down: "Session and account by touch", below). The greeter starts its `Exec` and gives greetd the session's environment (`XDG_SESSION_TYPE=wayland`,
  `XDG_CURRENT_DESKTOP` and `XDG_SESSION_DESKTOP` from `DesktopNames`), as SDDM does.
  A `session` that names neither a file there nor a program (a desktop removed since, or `yggdrasil`, the session's name until
  2026-11-29) is not offered: Yggdrasil's own session comes first in its place, or the first one there is.
- Accounts listed: user ids 1000 and up with a real shell.
- A second question from PAM (a changed-password prompt, a second factor) is refused with a message; use a terminal for those.

## Keyboard layout (YGG-493)

The login screen types with the system's keyboard layout, the one the installer sets up and Settings > Peripherals > Keyboard
changes (`localectl set-x11-keymap`): `/etc/X11/xorg.conf.d/00-keyboard.conf` (`XkbLayout`, `XkbVariant`, `XkbOptions`), else
the `XKBLAYOUT`, `XKBVARIANT` and `XKBOPTIONS` lines of `/etc/vconsole.conf`, else US. The desktop's compositor reads the same
files, and the installer gives the disk prompt and the text consoles the same layout, so a password is typed the same way at
each of them.

- **Where it comes from:** cage owns the keyboard and builds its keymap from libxkbcommon's `XKB_DEFAULT_LAYOUT`,
  `XKB_DEFAULT_VARIANT` and `XKB_DEFAULT_OPTIONS` (US without them), and the greeter types with the keymap cage sends it.
  `/usr/lib/yggdrasil/greeter-cage` (`packages/lock/src/greeter_cage.rs`, package yggdrasil-lock) reads the two files with
  the compositor's own reader (`yggdrasil_conf::keyboard`), sets the layout and, when there are some, the variant and the
  options (one of these inherited from the greeter's environment is taken out), and becomes `cage -s --
  /usr/bin/yggdrasil-greeter` (exec: greetd sees cage's exit status).
- **When:** at each start of the login screen. A layout changed in Settings reaches it the next time greetd starts it
  (after signing out, or at the next start of the computer); the desktop takes it at once.
- **A layout xkb cannot build** would leave cage with no keyboard at all, so greeter-cage tries it first and gives cage US
  instead (with a line on its standard error), as the compositor falls back to xkb's default. Anything in the files that is
  not an xkb name (letters, digits and `_-,:+()`) is dropped before that.
- Tests: `yggdrasil-conf`'s `keyboard.rs` (the installer's and localectl's lines, which file wins, what is dropped),
  `greeter_cage.rs` (the layout as the three variables, a layout xkb cannot build) and `tests/greeter_cage.rs`: greeter-cage
  with a stand-in `cage` alone on its PATH, a script that prints its arguments and the XKB variables (never the real cage or
  the greeter): the login screen's command line, this machine's layout from /etc (US only when greeter-cage's standard error
  says xkb cannot build it), inherited variables replaced or taken out, and cage's exit status passed on. The layout it
  expects comes from /etc and that line, never from what cage was given, so a greeter-cage that ignores /etc fails it on a
  machine set up with a layout other than US; on one set up with US it cannot tell such a greeter-cage apart.

## Num Lock at the login screen

The login screen takes Num Lock as on, so the number pad types digits in a password; `numlock = off` in greeter.conf leaves it as
cage has it (off). The greeter is a client of cage, which owns the keyboard and its lights, so it sets Num Lock in its own copy
of the key state (`locked_with_numlock`: the Num Lock key in cage turns it round, to off and on again); the keyboard's light is
cage's and is not touched. The account's choice in Settings > Keyboard ("Num Lock at sign-in") is for the desktop session: the
login screen runs as `greeter` and does not read it. The disk-unlock prompt before the system starts is a step of its own (the
initramfs), which neither this screen nor the session sets: its Num Lock is whatever the firmware left. Test:
`the_number_pad_types_digits_with_num_lock_set_and_the_key_turns_it_round` in greeter.rs.

## Power buttons and the default picture (YGG-34)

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

## Text size and high contrast (YGG-34)

- The login screen runs as `greeter` and cannot read anyone's panel.conf, so it has a copy of its own:
  `/var/lib/yggdrasil/greeter/accessibility.conf` (`text_scale = 100..250`, `high_contrast = yes|no`). Settings >
  Accessibility > Login screen > **Use these at the login screen too** writes the account's text size and high contrast
  there through the same root helper as the main display (`pkexec /usr/lib/yggdrasil/greeter-display --accessibility SIZE
  on|off`, polkit action `org.yggdrasil.greeter.main-display`: yes without a password for an account signed in at this
  computer, no for anyone else), again whenever either changes while it is on; turning it off removes the copy
  (`--accessibility off`). The latest account to turn it on wins. Without the copy the login screen looks as it always did.
- **Bigger text:** the account, the greeting, the field, the line under it and the power buttons (at most 1.75 times) grow
  with it, in every design, as far as the sign-in still fits the screen; the clock is big already.
- **High contrast:** black instead of the wallpaper, white text, the field and the buttons black with a white outline, the
  accent moved toward white until it reads at 7:1 on black (and black on it, for the initials and a button's question),
  the error line in a light red (10:1).
- Reduce motion is not copied: the login screen has nothing that moves.
- The copy is read as strictly as the display's: root's, writable by nobody else, a plain file (never through a link), at
  most 256 bytes, only comments, blank lines and the two keys once each with exactly those values; anything else and it
  is ignored (`yggdrasil_conf::greeter::parse`, tested with hostile lines). It holds two values and names no program or path.
- Tests: the copy's parser, its trust checks and the helper's arguments (yggdrasil-conf), the helper writing it (0644
  whatever the umask), Settings' command, the high-contrast colours (`readable_on_black` at 7:1 for several accents) and
  a Split picture at 1.5 times in high contrast (design.rs), and in cage with the test build: a copy saying 150 percent and
  high contrast gives a black screen with the bigger picture in the brightened accent and a black initial; the same copy
  made writable by others is ignored (the test build reads `YGGDRASIL_GREETER_ACCESSIBILITY`, owned by the test, instead
  of the system's copy).

## On-screen keyboard (YGG-32)

The login screen has the lock screen's own keyboard ([LOCKSCREEN.md](LOCKSCREEN.md), "On-screen keyboard";
`packages/lock/src/osk.rs`): the round button with the keyboard sign beside the password field shows or hides it, on the main
display, and its keys are pressed with a click or a finger's tap (the greeter takes the touchscreen for this and the power
buttons). The power buttons move up above it while it shows. The login screen cannot tell whether a 2-in-1 is folded into a
tablet (the tablet watcher runs in a signed-in session), so here the button is the only way to show it. Screen readers get the
button and the keys as on the lock screen. Test: the last part of
`the_power_buttons_and_the_picture_of_an_account_without_one_are_on_the_main_display` in `tests/greeter_screens.rs` (the test
build in cage: Ctrl+O in `YGGDRASIL_GREETER_TEST_KEYS` clicks the button where it was drawn; the keyboard drawn along the
bottom of the main display, the other screens still black, no power button pressed).

## Session and account by touch (YGG-92)

F2 stays the way to change the session, and Down and Up the way to change the account, with the hint line under the field as
before; with a mouse or the keys nothing else shows. With a finger there was no way at all, so:

- **When:** from the first touch on the screen (a tap anywhere, also on the black screens) until the login screen goes. I
  wanted these in tablet mode, but the login screen cannot see tablet mode: the tablet watcher runs only in a signed-in
  session, and the greeter is a Wayland client of cage, which reads no tablet switch. A finger on the screen is what says
  nobody is at a keyboard, so a touch is the trigger, and the screen stays as it is for a mouse or the keys.
- **What:** top left on the main display, a box with the chosen session's name ("Yggdrasil session") and a small arrow, and
  beside it, when the login screen lists more than one account, a box with the chosen account's name. They are drawn as the
  power buttons are (the same height, text size, margin and look; in high contrast black with a white outline), and only
  when there is more than one to choose from.
- **How:** a tap on a box opens its list under it (the box outlined in the accent): the sessions F2 goes through, in the same
  order, or the accounts; the chosen one is filled with the accent. A tap on a name picks it and closes the list; a tap
  anywhere else, the box again or Escape closes it without a change. Picking another account takes away what was typed (it
  was typed for the one before), as Down and Up wait until nothing is typed.
- **Where it never goes:** the boxes and the lists stay in the room above the on-screen keyboard while it shows, never reach
  the power buttons' row (a list too long for the room goes on in a second column, or starts over the boxes) and never cover
  the keyboard's button beside the field, in all four designs (`packages/lock/src/picker.rs`).
- **Screen readers** get the session and the account as combo boxes ("Session", "Account"; the value is the chosen one's
  name, expanded while its list is open) with the names as options, the chosen one selected. They are in the tree whenever
  there is more than one to choose from, drawn or not; a reader's click on the box opens or closes the list, a click on an
  option picks it (`packages/lock/src/a11y.rs`).
- Nothing new is read: the sessions are the same list as F2's, from `/usr/share/wayland-sessions` as before, and the accounts
  the same as Down and Up's.
- Tests: `picker.rs` (the boxes and every list, open or closed, never on a power button, the keyboard's button or a key in
  any of the four designs, at 1280x720, 1920x1080, 800x1280 and 1024x600, the usual look, 1.5 times in high contrast and
  2.5 times, the keyboard shown or not; a tap finds the box and the row; the chosen row in the accent made readable),
  `a11y.rs` (the combo boxes, their options and a reader's clicks), and the end of
  `the_login_screens_copy_of_the_accessibility_settings_is_read_and_a_finger_picks_the_session_and_the_account` in
  `tests/greeter_screens.rs` (the test build in cage, in turn with the other runs of that test): two made-up sessions and two
  made-up accounts; no drop-down before a touch, the drop-downs top left on the main display after the first one; then taps
  open the session list and pick the other session, open the account list and pick the other account, and a password and
  Enter go to a stand-in for greetd (a socket of the test's own, `GREETD_SOCK`), which records the account and the session it
  was asked to start. The test build alone reads `YGGDRASIL_GREETER_SESSIONS` (a folder of made-up session files) and takes
  Ctrl+T, Ctrl+P, Ctrl+U and Ctrl+N in `YGGDRASIL_GREETER_TEST_KEYS` as a finger's taps (on an empty corner, on the session
  box, on the account box, on the first other name in the open list).

## Several screens

The sign-in (clock, account, password) is on the **main display** only; every other screen is plain black, in the same frame.

- Why it was at the far right: cage (`-m extend`, its default) puts all screens side by side and makes the one full-screen
  window as big as all of them together. The greeter drew one picture over that whole space, and the Split design puts its
  sign-in panel at the right edge, so it landed on the rightmost screen.
- Now the window is black (one black pixel stretched over it, wp_single_pixel_buffer + wp_viewporter; no memory) and the sign-in
  is a subsurface of its own, the main display's size, placed over that screen (`packages/lock/src/screens.rs`). The places
  come from xdg-output, the names, makers and models from wl_output; screens plugged in or out while it is up are followed.
  A compositor that keeps the window on one screen gets the sign-in over the whole window.
- No screen is switched off: black only. Turning outputs off can end in a flip timeout on NVIDIA, and cage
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
  where they are (the pointer is used only for the main screen's buttons, the drop-downs and the keyboard), and placing them would be an output configuration (a commit to the graphics
  driver) at the login screen, the kind of change avoided on NVIDIA.
- Tests: the main screen from made-up screen lists (no choice, a choice, a choice not connected, odd places), the copy's
  parser with hostile input, the helper's writing, and `packages/lock/tests/greeter_screens.rs`: the greeter in cage with
  three headless screens, pixels checked (sign-in on exactly one screen, the others all black), in CI too.

## Tests

- The protocol part (`greetd.rs`) has unit tests: right password, wrong password, info messages, a second question, a dead
  connection. With a stand-in greetd a wrong password shows "Wrong password" and cancels the session; the right password sends
  `start_session` with the session's command and the greeter exits 0.
- Run with the real greetd (greetd 0.10.3, cage 0.3.1): greetd opened the greeter's PAM session for the `greeter` account, and
  cage and the greeter started and stayed up. greetd switches to its terminal by itself (`switch = true` is its default), so a
  test instance takes the screen.
- `packages/lock/tests/greeter_screens.rs` runs the greeter in cage on three headless screens in CI (above).

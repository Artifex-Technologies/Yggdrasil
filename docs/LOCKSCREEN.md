# Lock screen

Yggdrasil has its own locker, `yggdrasil-lock` (Rust, tiny-skia, PAM). It uses the Wayland
`ext-session-lock-v1` protocol, which Yggdrasil's compositor offers (COMPOSITOR.md), so it is the
lock screen of the Yggdrasil session: when logind asks the session to lock (Super+L,
`loginctl lock-session`, the idle timer) or the machine is about to sleep, `yggdrasil-idle` starts
it.

## Designs

Pick one in Settings > Appearance > Lock screen, or set `design = split|classic|zen|poster` in
`~/.config/yggdrasil/lock.conf`. Default: Split.

- **Split**: wallpaper on the left, clock bottom-left, frosted sign-in panel on the right.
  Inspired by the Split design in Omarchy's Lock Screen Explorer (MIT, (c) 2026 SirJul1337);
  it is redrawn natively, no QML or Quickshell code is used.
- **Classic**, **Zen**, **Poster**: our own.

## Text size and high contrast (YGG-29)

The lock screen draws with the signed-in account's own Settings > Accessibility (its `~/.config/yggdrasil/panel.conf`, read
as the screen locks): the name, the field, the date and the messages grow with "Text and control size" as far as the sign-in
fits, and High contrast makes it black and white (no wallpaper, white text, the field outlined, the accent brightened to read
at 7:1 on black). It shares these looks with the login screen ([LOGIN_SCREEN.md](LOGIN_SCREEN.md)). Proof:
`the_lock_screen_follows_the_accounts_high_contrast` in packages/compositor/tests/apps.rs (the test build on the headless
compositor: black and white, and it still unlocks); the design tests in `packages/lock/src/design.rs`. A preview is drawn in
the usual look.

## On-screen keyboard (YGG-32)

The lock screen draws its own password field, so a keyboard program (wvkbd, on a layer the lock covers) cannot type into it.
It has a keyboard of its own instead (`packages/lock/src/osk.rs`, shared with the login screen):

- **Shown by** the round button with the keyboard sign beside the password field (a click or a tap; again: hidden). On a 2-in-1
  folded into a tablet with no keyboard plugged in it shows as the screen locks: the lock asks the tablet watcher
  (`keyboard?` on its socket in the runtime folder, off the drawing thread); no watcher, or no answer within a second, and it
  waits for the button.
- **Keys:** the digits, the letters (QWERTY), Shift (the next letter in capitals; pressed again: off), a page of symbols
  (`?123`, with every printable ASCII sign; `ABC` goes back), Backspace, Space and Enter. A click or a finger's tap presses a
  key: the lock takes the pointer and the touchscreen for this alone. The real keyboard types as before, at the same time.
- **Placed** along the bottom, with the design moved up into the room above it, so the field and the dots stay in sight in
  every design. It grows with the account's text size (rows 52 pixels high at 100 %, never more than 45 % of the screen's
  height) and follows high contrast (black keys outlined in white, Enter and Shift in the brightened accent).
- **Nothing it draws tells what was typed:** no key lights up when pressed, nothing grows or pops up under the finger, and the
  field shows dots as before. A screen reader finds the button ("Show the on-screen keyboard", "Hide the on-screen keyboard")
  and, while the keyboard shows, its keys as buttons named after the key ("q", "Shift", "Backspace") in a group "On-screen
  keyboard"; a reader's click presses one. Nothing is announced when a key is pressed, and what was typed is never in the tree.
- `yggdrasil-lock --preview DESIGN --out FILE --keyboard` draws a design with the keyboard shown.
- Proof: osk.rs's tests (every printable ASCII character is on a page, Shift for one letter, the pages, the keys inside their
  block and hit where they are drawn, the button beside the field or under it), design.rs's
  `with_the_on_screen_keyboard_every_design_keeps_its_field_and_button_above_it` (four designs, three screen sizes, the usual
  look and 150 % in high contrast), a11y.rs's tests (the keys as buttons with their names, no value anywhere, a reader's clicks);
  on the headless compositor `the_lock_screens_own_keyboard_types_the_password_with_clicks_and_taps` (packages/compositor/tests/
  apps.rs: the button clicked, the keyboard drawn, a wrong password clicked in and refused, then the right one typed with
  clicks and finger taps, Shift, a digit, Space and the symbols page among them, and the lock ends unlocked; the test build
  writes where it drew the keys to `YGGDRASIL_LOCK_TEST_KEYMAP` for the test to click them), and `tests/a11y/lock_a11y.sh` (a
  reader's click shows the keyboard, the keys are buttons, a reader's clicks on them type the password and unlock).
- Known limitations: US letters and ASCII signs only (no accents, no other layouts); a key acts as it is pressed (a finger
  that slides off still types); the keyboard is drawn on every screen.

## Previews

`yggdrasil-lock --preview DESIGN --out FILE.png [--size WxH] [--typed N] [--message T] [--wallpaper P] [--user U]`
renders a design to a picture without touching Wayland or locking anything. Never test the locker
on the live session; use a nested compositor.

## Safety cases

What happens when something goes wrong while the screen is locked, and what shows it:

| Case | What happens | Shown by |
| --- | --- | --- |
| The locker crashes | The session stays locked and nothing of it shows; a new locker can take over and unlock (`yggdrasil-idle` starts one again) | `a_locker_that_dies_leaves_the_screen_locked` (packages/compositor/tests/behaviour.rs) |
| Several screens | Every screen is covered and all input goes to the lock until it unlocks; the real lock screen on two screens unlocks with the password | `the_lock_covers_every_output_and_takes_all_input_until_unlocked` (behaviour.rs), `the_lock_screen_covers_both_outputs_and_unlocks_with_the_password` (apps.rs) |
| Only the media keys | Volume and playback keys still work; no other shortcut reaches the session | `only_the_media_keys_work_on_the_lock_screen` (behaviour.rs) |
| Another program asks to lock | Refused (it is told `finished`); it can then neither unlock the session (its unlock is an error and the session stays locked) nor put up a lock screen of its own (only the lock screen that holds the lock is shown and gets the keys, so a fake one never sees the password). Both were possible with Smithay 0.7.0. Smithay's main branch, which the compositor is built on, fixes both itself (an unlock from any lock but the one holding the session is an error, and no surface of a refused lock is passed on); the compositor keeps its own check that only the surfaces of the lock holding the session are shown (state.rs, `new_surface`), since Smithay leaves that match to it while a lock waits for its answer | `a_refused_locker_cannot_unlock_the_session`, `a_refused_locker_cannot_show_its_own_lock_screen` (behaviour.rs) |
| A program gives its lock up (`destroy`) without unlocking | The session stays locked and nothing of it shows, as when a locker crashes: the compositor confirms a lock as it is asked for, so even a lock given up at once was already confirmed (its program gets a protocol error), and the next locker takes over and can unlock. A refused program giving its own lock up changes nothing for the one that holds the session | `a_lock_given_up_never_unlocks_the_session` (behaviour.rs) |
| A VT switch (Ctrl+Alt+F3) | Expected: the lock is the compositor's state, so switching away and back returns to the lock; the other VT is a separate login | not checked yet (by hand, on a real screen) |
| Suspend and resume | Expected: `yggdrasil-idle` locks before the computer sleeps; after resume the lock is up before anything of the session shows | not checked yet (by hand, on a real screen) |


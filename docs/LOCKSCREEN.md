# Lock screen

Yggdrasil has its own locker, `yggdrasil-lock` (Rust, tiny-skia, PAM). It uses the Wayland
`ext-session-lock-v1` protocol, which Yggdrasil's compositor offers (COMPOSITOR.md), so it is the
lock screen of the Yggdrasil session: when logind asks the session to lock (Win + L,
`loginctl lock-session`, the idle timer) or the machine is about to sleep, `yggdrasil-idle` starts
it.

From the moment a locker asks for the lock, the compositor draws nothing of the session and gives it no input; what a button, a
finger or a key held down kept going ends there. It tells the locker `locked` once every screen that is on has shown a frame
made after that (on the hardware, at the page flip of that frame), so `yggdrasil-idle`, which lets the computer sleep when it
hears it, does not let it sleep with the desktop still on a screen. A screen that does not answer is waited for one second,
and the log says which one it was. The lock screen takes keys from `locked` on (`packages/compositor/src/state/lock.rs`).

The lock screen follows the screens for as long as it runs. It asks to unlock for one thing only, the right password, and ends
once the compositor has unlocked the session. The password is checked on a thread of its own (`packages/lock/src/check.rs`),
one at a time, because a wrong one takes PAM seconds: meanwhile the lock screen covers a screen that comes and keeps its clock
going, and after half a second it says "Checking" where its messages stand, to a screen reader too. What is typed during a
check shows as dots and counts for the next try. What the compositor sends is read on a thread of its own as well
(`packages/lock/src/events.rs`): the compositor keeps only some hundred mouse moves for a program that does not read, and then
ends it, and painting the screens can take longer than that.

## Designs

Pick one in Settings > Appearance > Lock screen, or set `design = characters|doors|split|classic|mist|zen|poster`
in `~/.config/yggdrasil/lock.conf`. Default: Split. The list is `yggdrasil_conf::lock::DESIGNS`, for the lock and for Settings.

- **Falling characters**: the characters of the start screen and the screensaver, in the accent colour, and in the middle a
  quiet dark ground with the operating system's logo (its branding's `splash_logo`), the clock, the account's full name and the
  field. They fall at the screensaver's pace (60 pictures a second at most). See "What moves" below.
- **Paper doors**: sliding doors of paper, as in a Japanese house, that stand open to the wallpaper, with a beam above and
  floor boards below. The clock and the field stand on the right one; its lattice is only above and below them, never behind
  text. By day (Settings > Appearance: light) the paper is light with dark ink, in the dark style it is an evening's,
  as if a lamp stood behind it.
- **Split**: wallpaper on the left, clock bottom-left, frosted sign-in panel on the right.
  Inspired by the Split design in Omarchy's Lock Screen Explorer (MIT, (c) 2026 SirJul1337);
  it is redrawn natively, no QML or Quickshell code is used.
- **Mist**: our own. The wallpaper out of focus and a little darker, the date (written as my region does, in every design) and a large clock at the top, and at the bottom the
  account's picture, the full name, the field and one line for messages, or for what the keys do. On a low screen the picture is left
  out first, then the clock gets smaller and goes, and the name last. On the login screen the clock stands under the drop-downs,
  and the lower part above the power buttons, or beside them, where they need the room.
- **Classic**, **Zen**, **Poster**: our own.

Every design but Zen and Poster names the person whose password it wants: the full name, or the account's name when there is none
([LOGIN_SCREEN.md](LOGIN_SCREEN.md), "The name").

Split, Mist, Classic and Zen show the wallpaper and the clock until somebody is there: the next part.

**Where there is little room** (large text, a low or an upright screen, the on-screen keyboard, the login screen's power buttons and
drop-downs) nothing lies on anything else. Each design has its own places, and keeps them as long as everything fits. Where it does
not, the parts go one under the other into the largest free part of the picture, beside or above the power buttons: closer together
and with slightly smaller text first, then without the picture, the greeting, the clock and at last the name, and with much smaller
text only after that. The line under the field takes two lines where one is too narrow. Split's panel takes the whole width, with the
clock on it, where the clock has no room beside it (`packages/lock/src/design/room.rs`); its field and the keyboard's button
beside it have the same room to the left and to the right, unless the drop-downs take the left side. Test:
`nothing_lies_on_anything_else_in_any_design` (`packages/lock/src/apart.rs`) draws every design of the list, the lock's and the
login screen's, on eight screens from 1024x600 to 3440x1440, three of them upright, at six text sizes from 100 to 250 %, with
the keyboard and without, and compares the places of all words, buttons, keys and pictures. A new design is in it by being in
the list. `YGGDRASIL_TEST_SHOTS=DIR cargo test --bin yggdrasil-greeter apart::pictures` in `packages/lock` writes pictures of
the small screens into DIR.

![The lock screen in the Mist design](../assets/screenshots/lock-screen-mist.png)

Behind all but Falling characters and Classic's sign-in the wallpaper lies as it does on the desktop (Mist shows a soft copy of it): cut
around the middle its text file names, and a picture of painter's points sharp ([PANEL.md](PANEL.md), "The wallpaper";
`packages/lock/src/wall.rs`).
The lock screen draws in logical points, though: on a screen with a scale above 100 % the compositor enlarges what it drew,
so painter's points are softer there than on the desktop. The login screen shows its wallpaper the same way.

The colour scheme chosen in Settings > Appearance ([THEME.md](THEME.md#colour-schemes)) gives the designs its dark colours: the text,
Split's panel, the ground where there is no wallpaper, the on-screen keyboard. The paper and wood of the doors, and the dark that the
characters fall in, are the same in every scheme.

## At rest, and the sign-in (YGG-760)

In Split, Mist, Classic and Zen the lock screen rests as long as nobody is there: the wallpaper sharp and whole, the time and the
date, and nothing of the sign-in. Somebody's first sign brings the sign-in:

| Design | At rest | The sign-in |
| --- | --- | --- |
| Split | the wallpaper over the whole screen, the clock bottom-left | the panel slides in from the right |
| Classic | the wallpaper, with the clock where it stays | the wallpaper fades to black |
| Mist | the wallpaper sharp, the clock at the top | it goes out of focus as the sign-in comes up |
| Zen | the wallpaper a little darker, with the clock | the sign-in is there at once, in half the time of the others |

- **What brings it**: a key, a click, a tap, the wheel or a swipe with two fingers on the touchpad. The mouse only moved does not:
  a table that shakes is nobody. A click or a tap presses nothing in the sign-in it brings, the second one of a double tap neither.
- **The password can be typed straight away**: the first key is its first character, and all that is typed on the way counts,
  Enter too. Enter or Escape as the very first key only brings the sign-in; no empty password is ever checked. (On a screen that
  was switched off the first key lights it and is not typed, as before.)
- **What sends it away**: Escape in the empty field (with something typed it clears that first), or 30 seconds in which nothing
  happens. It stays while something is typed, while a password is checked, and while wrong passwords make you wait. A message has
  the 30 seconds too, and Escape sends it away.
- **How long it takes**: 0.3 seconds, Zen 0.15. That is counted by the clock and not in pictures: a slow computer shows fewer of them
  and is there at the same time. Unlocking never waits for it. With Reduce motion (Settings > Accessibility) there is no way between
  the two, and neither on a screen that is dark, nor when a key comes before the sign-in's picture is ready, just after locking.
- **What it costs** (`packages/lock/src/rest.rs`): the rest is painted first, so the screen is locked sooner than with the whole
  sign-in, and the sign-in's picture (Split's frosted panel, Mist's soft wallpaper) is made once that is on the screen. On the way
  the two finished pictures are only mixed or moved, and a key typed later paints the field and what is around it, not
  the screen. With 3440x1440 pixels a picture takes 20 MB; at rest there are up to five of them for a screen (Split, Mist; Zen three).
- **At rest the lock sleeps**: it waits for the clock's next minute (`packages/lock/src/tick.rs`, a timer that also ends when the clock
  is set, and a watch for another time zone) and for whatever comes from the compositor, the password's check, a screen reader. Nothing is looked at in between.
- A screen reader has the password field in both, with the focus. On several screens all of them do the same.
- Falling characters, Paper doors and Poster always show their sign-in, and so does the login screen in every design.
- `yggdrasil-lock --preview DESIGN --out FILE --rest` draws a design at rest.
- Proof: the tests of rest.rs (when it comes and goes, turning round on the way, a late picture), tick.rs and design.rs (nothing of
  the sign-in at rest, what a key changes lies inside the part that is painted for it); `the_sign_in_comes_up_when_somebody_is_there`
  and `a_lock_screen_at_rest_sits_still` in packages/compositor/tests/apps.rs (every sign that wakes it and the mouse that does not, a
  password typed on the way, Escape, the 30 seconds, Reduce motion, and that the program does not run once in four seconds at rest).

## What moves (YGG-603)

- **In step with the screen** (`packages/lock/src/pace.rs`): the lock paints a screen when the compositor says that it is ready
  for the surface's next frame. Our compositor does not say so for a screen that is dark, others say it late (once a second), and
  either way nothing is painted then, however long the lock stands: the lock asks again (less and less often, down to once in 48 seconds,
  when no answer comes at all) and goes on once the screen is lit. This holds for every
  design. Those that stand still are painted only when something on them changes (once a minute for the clock), where the lock
  painted one picture each second before. A key or a click is painted at once also on a dark screen: the screen lights up with
  it, and a screen reader is told of what was painted.
- **What it costs**: the falling characters are drawn into two buffers that are used in turn, and the clock and the field are
  painted once and laid over them (`rain::Layer`). The characters under the dark ground in the middle, which nobody would see,
  are not drawn.
- **How it opens**: with the right password the falling characters fade out in half a second, and the paper doors slide apart in
  0.7 seconds. The lock itself has to end at once then, and nothing it draws is shown any more. So the start screen's program does
  it (`yggdrasil-splash --opening`, `packages/lock/src/opening.rs`) over the desktop, where it takes no click and no key. The
  lock starts it while the password is checked and gives it the pictures, without the dots of the password: other programs can
  see the screen by then. If it is not ready within a quarter second the desktop is there at once.
- **Reduce motion** (Settings > Accessibility): the characters stand still, and the desktop is there at once. High contrast too:
  black, without characters and without lattice.
- On the login screen the characters stand still, and the doors are an evening's: the start screen comes after it.
- Proof: pace.rs's tests (60 and 180 Hz, a dark screen for a minute, lit again, a key in the dark, an answer that never comes),
  opening.rs's (the two programs' halves, one that is slow, what is left of the doors on the way), design.rs's (every text on
  both papers at 4.5:1 or more, the field on the paper at six screen sizes and text sizes up to 2.5 times, the opened doors put
  together are the same picture), rain.rs's.

**A wallpaper that goes through the day** ([PANEL.md](PANEL.md), "The wallpaper") has the same light here as on the desktop, or the one
chosen for it, and goes on with the day while a screen is lit: once a minute at most, and not at all in the dark (when the light is past
the lock asks for the next frame, and has another picture made only when the answer says that the screen is lit). It is read
on a thread that starts before anything else (`packages/lock/src/daywall.rs`), so the screen is locked as fast as with a photo. A
day file that is missing or damaged is one line in the log and the still picture on the screen. The login screen keeps the still picture.

**Words over a bright picture** (`packages/lock/src/readable.rs`): the clock needs a contrast of 3:1, everything small (the date, the
name, the field, the messages) 4.5:1. Where the picture under them is too bright for that, and only there, a soft dark shade
lies behind them, the field and Split's panel get darker, and Poster's minutes take a lighter tone of the accent. Over a dark
picture nothing changes. The paper of the doors and the dark ground among the falling characters need no shade. The same goes for the login screen. Proof: the tests there and in daywall.rs measure every word that a design
draws over white, over a bright sky, over black and white in turn, and over Himeji at noon and at half past ten in the evening.
Mist darkens the whole width of the top and the bottom instead, and its field stays lighter than what is around it.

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

- **Shown by** the round button with the keyboard sign beside the password field (a click or a tap; again: hidden). At rest the first
  click or tap brings the sign-in, and the button with it. On a 2-in-1
  folded into a tablet with no keyboard plugged in it shows as the screen locks, or at the first tap where the lock screen rests:
  the lock asks the tablet watcher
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
  `with_the_on_screen_keyboard_every_design_keeps_its_field_and_button_above_it` (every design, three screen sizes, the usual
  look and 150 % in high contrast), a11y.rs's tests (the keys as buttons with their names, no value anywhere, a reader's clicks);
  on the headless compositor `the_lock_screens_own_keyboard_types_the_password_with_clicks_and_taps` (packages/compositor/tests/
  apps.rs: the button clicked, the keyboard drawn, a wrong password clicked in and refused, then the right one typed with
  clicks and finger taps, Shift, a digit, Space and the symbols page among them, and the lock ends unlocked; the test build
  writes where it drew the keys to `YGGDRASIL_LOCK_TEST_KEYMAP` for the test to click them), and `tests/a11y/lock_a11y.sh` (a
  reader's click shows the keyboard, the keys are buttons, a reader's clicks on them type the password and unlock).
- Known limitations: US letters and ASCII signs only (no accents, no other layouts); a key acts as it is pressed (a finger
  that slides off still types); the keyboard is drawn on every screen.

## Previews

`yggdrasil-lock --preview DESIGN --out FILE.png [--size WxH] [--typed N] [--message T] [--wallpaper P] [--user U] [--rest]`
renders a design to a picture without touching Wayland or locking anything. Never test the locker
on the live session; use a nested compositor.

## Safety cases

What happens when something goes wrong while the screen is locked, and what shows it:

| Case | What happens | Shown by |
| --- | --- | --- |
| The locker crashes | The compositor and the session's programs go on, however it ended and however many screens it had covered; the session stays locked and nothing of it shows; a new locker can take over and unlock. `yggdrasil-idle` starts its own again within a second or so, at most five times a minute, and runs one at a time. A lock screen that the compositor threw out for a mistake in the protocol ends at once, so that one is replaced too | `a_locker_that_dies_leaves_the_screen_locked` (packages/compositor/tests/behaviour.rs), `the_session_outlives_its_lock_screens_on_two_screens`, `the_session_outlives_its_lock_screens_on_three_screens` (packages/compositor/tests/apps.rs: the real one killed, ended and thrown out, ten times each), `one_locker_and_one_thread_watching_it`, `a_locker_that_cannot_run_is_not_started_over_and_over` (packages/idle/src/lock.rs) |
| The session is locked and nobody starts a lock screen (another program's locker died, or ours ended too often) | Three seconds after the locker went, the compositor asks logind to lock the session again, as Win + L does, and `yggdrasil-idle` answers with our lock screen. While none comes it asks again after 6, 12, 24 and 48 seconds, then once a minute. It never asks while a locker is there or once the session is unlocked, and a compositor in a window never asks (its login session is the desktop around it) | `a_locked_session_without_a_locker_asks_for_one` (packages/compositor/tests/lock.rs), `a_session_left_locked_without_a_lock_screen_gets_ours` (packages/idle/tests/lock_again.rs: the compositor, yggdrasil-idle and the lock screen with a stand-in logind) |
| The locker hangs | It is asked for a sign of life when somebody presses a key or a button or touches the screen, once at a time; at rest nobody is asked. After ten seconds without an answer the compositor ends its connection, so the row above holds: the session stays locked, black, and `yggdrasil-idle` ends the program that hangs and starts another, about fourteen seconds after the key. Our lock screen answers without painting anything | `a_locker_that_hangs_is_ended_when_somebody_presses_something` (packages/compositor/tests/lock.rs), `a_lock_screen_that_hangs_is_replaced` (lock_again.rs: the real one, stopped) |
| `yggdrasil-idle` ends while its lock screen is up | The lock screen goes on, with nobody to restart it but the compositor's request (the row above): its unit ends and restarts `yggdrasil-idle` alone, and when the kernel ends one of the two for want of memory the other stays (`packages/idle/yggdrasil-idle-autostart.conf`). Back a second later, `yggdrasil-idle` asks the compositor whether a lock screen is there (`locker` on its control socket) and starts none beside it, whoever asks for the lock; before a sleep that one counts as its own. If the session is locked with no lock screen, it starts one at once. The screensaver ends with `yggdrasil-idle`, and the screens it had switched off are on again. At the session's end the unit's stop leaves the lock screen alone too: it ends with the compositor's connection. Safe Mode runs `yggdrasil-idle` in a unit without these settings: there the lock screen ends with it, and the next one has another up at once | `a_lock_screen_that_works_outlives_yggdrasil_idle`, `a_session_found_locked_without_a_lock_screen_gets_one_at_once`, `a_crash_of_yggdrasil_idle_leaves_no_screensaver_and_no_dark_screen`, `the_exit_code_says_whether_to_start_it_again` (lock_again.rs), `none_is_started_beside_a_lock_screen_of_somebody_elses` (packages/idle/src/lock.rs), `a_crash_brings_it_back_and_leaves_the_lock_screen_alone` (packages/idle/tests/units.rs: the unit's settings as systemd reads them). What systemd does by them as the unit runs: not checked yet |
| The computer is about to sleep | `yggdrasil-idle` waits for `locked`, three seconds at most. It comes once every screen that is on has shown a frame of the lock; a frame of the desktop still on its way does not count, nor one the GPU refused: that screen is drawn again, whole, at each refresh until the GPU takes it. A screen that is switched off counts once it is dark, and with all of them dark the answer comes at once | `locked_is_told_once_every_screen_has_shown_a_frame_of_the_lock`, `screens_that_are_off_are_not_waited_for`, `a_frame_the_gpu_refuses_does_not_count_as_shown` (lock.rs) |
| A screen never shows the lock's frame | `locked` comes after one second all the same, with a line in the log that names the screen; nothing keeps running afterwards | `a_screen_that_does_not_answer_is_waited_for_a_second_and_nothing_goes_on_after` (lock.rs) |
| Something is held down as the session locks | It ends there. A drag is cancelled and its picture goes, a window being moved or resized stays where it is, a finger is cancelled, a game that holds the pointer lets go of it, a volume key stops repeating, the window switcher closes. The program under the pointer hears it leave. Nothing of it starts again at the unlock, and a button held on the lock screen as it unlocks is let go unheard | packages/compositor/tests/lock_input.rs; `a_drag_ends_as_the_session_locks`, `an_x11_programs_drag_ends_as_the_session_locks` (dnd.rs) |
| Input while locked | No program of the session hears a key, a button, the wheel, a touch or the mouse's motion, X11 programs included, and none can take the lock screen's keyboard. What an on-screen keyboard's program types goes to the lock screen | `nothing_of_the_session_takes_the_lock_screens_keyboard`, `an_x11_window_hears_and_takes_nothing_behind_the_lock` (lock_input.rs), `a_virtual_keyboard_types_into_the_lock_screen_and_no_window` (vkbd.rs) |
| The password's check takes long | The lock screen goes on (above), however fast the mouse is moved meanwhile. One that ends during a check unlocks nothing | `the_lock_screen_goes_on_while_a_password_is_checked_on_one_screen`, `the_lock_screen_goes_on_while_a_password_is_checked_on_two_screens`, `passwords_typed_during_a_check_are_tried_in_turn`, `a_lock_screen_that_ends_during_a_check_unlocks_nothing` (apps.rs, with a check as slow as the test wants it), `tests/a11y/lock_a11y.sh` (a screen reader hears "Checking") |
| Several screens | Every screen is covered and all input goes to the lock until it unlocks; the real lock screen on two screens unlocks with the password | `the_lock_covers_every_output_and_takes_all_input_until_unlocked` (behaviour.rs), `the_lock_screen_covers_both_outputs_and_unlocks_with_the_password` (apps.rs) |
| A screen is plugged in while locked | Its first picture is black, at every scale, whatever windows or panels are on it; the lock screen covers it at once, with what was typed so far, the message and the on-screen keyboard | `a_screen_that_comes_while_locked_never_shows_the_session` (lock.rs), `a_screen_plugged_in_while_locked_shows_the_lock_screen_and_unlocks`, `what_was_typed_and_the_locks_keyboard_survive_a_change_of_screens`, `screens_that_change_as_the_lock_screen_starts_are_covered` (apps.rs) |
| The screen it was locked on is unplugged (a laptop taken from its dock) | The keyboard goes to the lock on a screen that is left, and the password works there. The keyboard is on a lock surface whenever there is one, and the pointer on the one that is under it: a click on the on-screen keyboard counts without moving the mouse first. A screen whose lock surface the locker gave up shows black | `a_screen_plugged_in_while_locked_shows_the_lock_screen_and_unlocks`, `what_was_typed_and_the_locks_keyboard_survive_a_change_of_screens` (apps.rs), `the_keyboard_is_on_a_lock_surface_whenever_there_is_one`, `a_lock_surface_given_up_by_its_role_alone_is_none_any_more` (lock.rs), `a_click_counts_on_a_lock_surface_that_came_under_a_mouse_at_rest` (lock_input.rs) |
| The only screen loses its link (many monitors drop it as they go to sleep) | The screen is kept for as long as that takes, and a lock does not wait for it. When the link is back it is the same screen: its lock surface, windows and panels are where they were. When another monitor comes instead, on its connector or on another one, that one takes its place and its windows, and nothing is left of the first. When Settings has another screen off, it goes on for that time if it is a laptop's own or is plugged in then, two seconds after the link went; a second monitor that is off stays off | packages/compositor/tests/links.rs (each case unlocked and locked), `the_last_screen_is_not_waited_for_while_its_link_is_gone` (lock.rs); not checked yet with a real monitor |
| Screens come or go while `locked` is awaited | One that comes is waited for as well, one that is unplugged or switched off no longer | `screens_that_come_and_go_while_the_lock_waits` (lock.rs) |
| There is no screen at all | The lock screen stays, the session stays locked, and the next screen is covered; the lock screen never unlocks for want of a screen, also when it took over from one that died | `a_lock_screen_without_a_screen_waits_for_one_and_never_unlocks` (apps.rs) |
| Only the media keys | The volume, playback and brightness keys still start their programs; no other shortcut works, nor a media key that shortcuts.conf gave something to do with the windows | `only_the_media_keys_work_on_the_lock_screen` (behaviour.rs), `a_media_key_bound_to_the_windows_leaves_the_lock_screen_its_keyboard` (lock_input.rs) |
| Another program asks to lock | Refused (it is told `finished`), also while the first still waits for `locked`; it can then neither unlock the session (its unlock is an error and the session stays locked) nor put up a lock screen of its own (only the lock screen that holds the lock is shown and gets the keys, so a fake one never sees the password). Both were possible with Smithay 0.7.0. Smithay's main branch, which the compositor is built on, fixes both itself (an unlock from any lock but the one holding the session is an error, and no surface of a refused lock is passed on); the compositor keeps its own check that only the surfaces of the lock holding the session are shown (state/lock.rs, `new_surface`), since Smithay leaves that match to it while a lock waits for its answer | `a_refused_locker_cannot_unlock_the_session`, `a_refused_locker_cannot_show_its_own_lock_screen` (behaviour.rs), `a_second_locker_is_refused_while_the_first_waits` (lock.rs) |
| A program gives its lock up (`destroy`) after `locked` | A protocol error: the session stays locked and nothing of it shows, as when a locker crashes, and the next locker takes over and can unlock. A refused program giving its own lock up changes nothing for the one that holds the session | `a_confirmed_lock_given_up_never_unlocks_the_session` (behaviour.rs) |
| A program gives its lock up before `locked` | The session is unlocked again if it was that lock alone that locked it. In a session whose earlier locker died it stays locked. Asking to unlock before `locked` is a protocol error, and the session stays locked | `a_lock_given_up_before_its_answer_unlocks_only_what_it_locked` (lock.rs) |
| The locker is killed before `locked` | The session stays locked, also one that was not locked before; the next locker takes over, hears `locked` for itself and can unlock | `a_locker_killed_before_its_answer_leaves_the_session_locked` (lock.rs) |
| A VT switch (Ctrl+Alt+F3) | Expected: the lock is the compositor's state, so switching away and back returns to the lock; the other VT is a separate login | not checked yet (by hand, on a real screen) |
| Suspend and resume | Expected: `yggdrasil-idle` locks before the computer sleeps; after resume the lock is up before anything of the session shows. `locked` at the page flip, the frame drawn again after a refusal and the dark screen are the hardware backend's own code (`src/udev.rs`), which the headless tests do not run: they test the same rules on simulated screens | not checked yet (by hand, on a real screen) |


# Notifications

Yggdrasil's own notification service lives in the panel (`packages/panel/src/notify.rs`).

## What it does
- Serves `org.freedesktop.Notifications` (Notify, CloseNotification, GetCapabilities, GetServerInformation, and the
  NotificationClosed / ActionInvoked / NotificationReplied signals). Any app that uses `notify-send` or libnotify just works.
- Keeps up to 200 notifications in `~/.local/state/yggdrasil/notifications.json` until you open or clear them (they survive a
  panel restart or a reboot). When it is full the oldest goes for a new one, but never a question that waits. Changes that come close
  together are written once: the list waits up to a second for more, and is written at once when I sign out or the panel ends, so
  only a crash or a power cut can lose that last second. Nothing is timed while nothing changed. A reminder and the note of a
  critical alert are written down as told only once the list is in its file. Code: `saver.rs` (`Later`). Tests:
  `changes_close_together_are_one_write`, `many_changes_are_one_write_and_none_is_lost_at_the_end`.
- Shows them **grouped by app, the groups ordered by their newest notification**. A group with more than one has a count badge;
  clicking it opens it out to list them all (newest first); clicking again folds it. Clicking one notification (or a group of one)
  **goes to the app**: it sends the app its `default` action (apps like chat and mail clients use that to open the right
  conversation or message), then brings the app's window forward, or starts the app. The notification is then removed. A question
  that waits has only its buttons for that (below). One that is longer than its row has a small caret that opens the row out to the
  whole text ("A text longer than a line", below).
- **Pop-ups**: a new notification slides in at the bottom right of the main screen for 7 s (14 s if critical), counted from when it
  is first drawn, so one that comes while the desktop starts is seen; up to three stack. One that I move the pointer onto stays
  until the pointer leaves it, and so do those below it, or it would slide from under the pointer; those above it go in their time.
  One that comes up under a pointer at rest does not stay for it. Each shows up to three lines of its text (below).
  A question that waits for an answer stays until it has one, two of them at most ("A question that waits for an answer", below).
  Low-urgency ones skip the pop-up, and so do most while a full-screen window has the focus (below). Clicking the pop-up opens it;
  the x puts it away but keeps it in the list.
- **Security alerts** (Heimdall's, or any security monitor's: the OS's `security` integration, docs/INTEGRATIONS.md) arrive as
  notifications under its name (from its local API's `GET /v1/alerts/wait`, [PANEL.md](PANEL.md); warnings and critical by default).
  A blocked app that connected opens its page in Settings > Apps when clicked. Of what is already in Heimdall's list when I sign
  in, only critical alerts I was not told of yet pop up, once ("Critical alerts from before the sign-in", below).
- **Clear all** (and a small x on a group or a notification when the pointer is on it).

## Where it shows (Settings > Appearance > Notifications)
- Fylgja's **Notifications** section.
- Or, with "Notification Center pane" on, a **pane down the right edge** that opens with the calendar (click the date): the
  calendar on top, the list below, flush with the screen edge.
- Settings: Pop-ups on/off; the pane on/off; Heimdall alerts: Off / Critical / Warnings / Everything (`notify_toasts`,
  `notify_pane`, `heimdall_alerts` in `~/.config/yggdrasil/panel.conf`).

## Owning the name
Only one program can own the name `org.freedesktop.Notifications`. What decides it:
- **mako**, where it is installed, ships a D-Bus *activation* file for the name in `/usr/share/dbus-1/services`, so an early
  notification could wake it. Labyrinth OS therefore ships a file that comes first,
  `/usr/local/share/dbus-1/services/org.freedesktop.Notifications.service`. It names the panel's own unit,
  `SystemdService=app-yggdrasil\x2dpanel@autostart.service` (the one systemd makes from the autostart entry), so D-Bus asks
  systemd to start the panel there: it gets the unit's drop-in (restart after a crash) and is the same panel the session's
  autostart and the crash recovery look after, never a second one beside them. dbus-broker passes the escaped name to systemd as
  written (checked with a test unit). Its `Exec=labyrinth-notify-activate` stays for a D-Bus daemon without systemd
  activation: it starts the panel if it is not running and waits until the panel owns the name.
- That unit starts only inside a graphical session: its drop-in has `Requisite=graphical-session.target`. When a notification
  is sent while I am signed in on a text console alone (a tty), D-Bus's start of the panel is refused before the panel runs and
  no unit is left failed (before, the panel started there with no display, ended, and its restarts left the unit failed). In
  Safe Mode, which stops the graphical session's target, a notification no longer starts the installed panel beside Safe Mode's
  own. `packages/panel/tests/units.rs` asks systemd's own test mode: started alone, as D-Bus starts it, the unit needs an active
  graphical session; started with the session, it starts with it.
- The panel also asks to replace an owner that allows it and retries every 10 s.
- Tested on my machine: with the panel killed, `notify-send` started the panel through D-Bus and the notification landed.

## Buttons, Do not disturb, unread count
- **Buttons on pop-ups:** an app's own actions (besides "default", which is a click on the pop-up) show as up to three buttons on its pop-up (long labels are shortened to fit); pressing one tells the app (`ActionInvoked`) and removes the notification. The firewall's Allow / Allow all / Deny are such buttons. In the lists they are there too, as long as the app is ("Answering from a list", below).
- **Do not disturb:** a switch at the bottom of the list and in Settings > Appearance > Notifications (`notify_dnd`). No pop-ups and no sounds while on, but for two kinds that would do harm unseen ("Full screen, and what always shows", below), which also stay when it is turned on while they are up; everything is still kept.
- **Focus** is Do not disturb that ends by itself. At the foot of the list in Fylgja and in the pane, "Focus 30 min" starts one; while it
  runs, "Focus until 5:42 PM" is there between minus and plus, which move its end by a quarter of an hour, and a click on the words
  ends it. The next one lasts as long as this one was made (`focus_minutes` in panel.conf, 5 to 240). The foot says the time and not
  the minutes left, so the panel does not wake to count. Code: `notify::foot`, `PanelConf::move_focus`. Test:
  `a_focus_starts_in_the_lists_foot` (packages/compositor/tests/apps.rs). The Windows-style layout's notification centre has its own, below.
- **Unread badge:** a purple count beside the clock in the bar for notifications that arrived since the list was last looked at (Fylgja's Notifications section, or the pane, counts as looking). Click it to open the list. Kept in memory only.

## A text longer than a line
A warning of the system says what happened and what to do about it, in several sentences. Every place that shows a notification used
to cut it to one line, and nobody could read it to the end.
- **The pop-up** has up to three lines of the text, broken between words, with the app's own line breaks kept and "…" at the end when
  there is more. Its title takes a second line when it does not fit in one. The card is as high as its words need, with its buttons
  and its reply field along the foot. While it is up it gets no lower, so a text that changes its length again and again does not make
  the pop-ups above it jump.
- **Where three such cards do not fit** (a small screen, large text) all of them show two lines of their text, or one. The buttons and
  a reply field are always whole. When that is not enough a second question makes way for what is no question, and then there are
  fewer pop-ups. Where not even one fits with a line of its text, it has its title alone, in one line. The rest is in the list.
- **In the lists** (Fylgja's Notifications section, the right-hand pane, the Windows-style layout's notification centre) a row has
  one line of its text. One whose title or text does not fit has a small caret at its right, and it is always there: a finger has
  no pointer that could bring it out. A press on it opens the row in its place, to the whole title and the whole text, and another
  closes it. A click anywhere else on the row does what it always did. Several rows can be open, and stay so until the list closes
  or the notification goes. Folding a group closes its rows; a row that is open shows in a folded group too, as a question does.
- **What is read stays in place.** While others come and go, the open row I am reading (or else the first row in view) stays where it is
  in the list; only a list that shows its top goes on showing it, since the newest come there. An open row gets no lower until it is
  closed: one whose text changes its length again and again (a copy that names its files) would move what is under it each time, and no
  press on a question there would ever count.
- **A row higher than the list** goes on below the list's foot. The wheel, a finger that drags the list (so a tap there counts as
  the finger is lifted) and Down bring the rest. A question's buttons are at its end, under the text, and take a press once they
  are in view whole.
- **With the keyboard** the carets are stops as a question's buttons are, in the order I see them: Up and Down go a line at a
  time, Left and Right stay in the row, Tab goes through them all, and Enter or Space opens the row or closes it. The list
  follows, so the row is in view; through a row that is higher than the list Down and Up scroll first. A row with neither a caret
  nor buttons is no stop, but for the notification centre, where every row and every button is one ([PANEL.md](PANEL.md)).
- **A double click** on a caret opens the row and does no more: for half a second a press at that place counts on nothing, since the
  open row may have come under the pointer there, and a click on it would open its app. A row that opens above a question moves that
  question, so its half second (next section) starts again.
- **Opened again**, a list starts from its top, or at a question that waits.
- **Screen readers** get the whole text in any case, and find the caret as a button of its notification: "Full text, hidden", or
  "shown" while its row is open.
- **How much is kept**: up to 1,000 characters of a title and of a text (400 before). An answer about a crash has up to 900, and
  several of the system's warnings say only at their end what to do.
- **Light**: no timer. A text is measured once for as long as the list is open. One draw of 200 notifications with titles and texts of
  400 characters takes 4 to 13 ms in Fylgja and 12 to 44 ms in the notification centre (81 to 130 and 58 to 124 ms before; a release
  build on my PC while it was busy).
- Tested: the breaking of lines in `packages/panel/src/fylgja.rs` (a long word, line breaks, empty lines, wide and combining
  characters), the heights, the stops, the scrolling and what takes a press in `notify.rs` and `centre.rs`, the caret for a reader in
  `a11y.rs` and over AT-SPI in `tests/a11y/panel_a11y.sh`, and end to end on the headless compositor
  (`packages/compositor/tests/apps.rs`):
  - `a_long_warning_is_read_on_its_pop_up` (its heights, its text getting shorter, the empty room above it taking no click) and
    `pop_ups_are_whole_on_a_small_screen_with_large_text` (three with buttons and a reply field, 1366x768 with text at 250 %).
  - `a_question_makes_way_where_there_is_no_room_for_it` (1024x600 with text at 250 %; back on a larger screen, and on another main
    display).
  - `the_smallest_screen_has_room_for_a_notification` (1024x600 with text at 250 %: a whole notification in each list, the month by a
    click on the date, and a pop-up with buttons and a reply field on a screen scaled to 150 %).
  - `a_long_text_opens_out_in_every_list` (the mouse, a finger, a double click, the list closed and opened again),
    `a_finger_that_scrolls_a_list_presses_nothing` and `a_row_higher_than_its_list_is_read_to_its_end` (1366x768: the keys with text at
    150 %, the wheel and a finger at 250 %; at the end a question is answered).
  - `one_press_answers_no_question_that_only_just_came_there` has a row that opens above the question.

## A question that waits for an answer
A question is a notification with two buttons or more that its app asked to keep until it is answered (`expire_timeout` 0,
`notify-send -t 0 -A ... -A ...`), as the firewall's Allow / Allow all / Deny, whose program waits up to five minutes. I can answer
it for as long as it is asked:
- **Its pop-up stays** until I answer it, close it with the x, or its app takes it back (`CloseNotification`). The x only puts the
  pop-up away: the question still waits in the list.
- **One press answers one question, and only one I could read.** A button takes a click, a tap or Enter once its question has been
  in that place, with those words, for half a second. So a double click does not answer the next question as it slides into the
  place of the first, and one that comes, moves or changes under my finger is not answered by a press meant for something else.
  While its screen is off or covered whole (by the lock screen, the screensaver, the idle watch's dimmed or black cover, the frozen
  picture of a screenshot) I do not see the question: the click that wakes the screen answers nothing, and the half second starts
  when the desktop is back. Nothing is timed for this: at the press the panel compares when the question came there, and asks the
  compositor since when the screen shows the desktop (`shown`). A busy compositor may take a moment to say so: the press waits for that,
  ten seconds at most, and then it is forgotten, as it is when the compositor hangs up without an answer. A screen reader's click names its button, so it counts at once (and
  finds nothing once the app asks something else there). Other notifications' buttons are as quick as ever.
- **What the compositor draws over the panels** hides a question too, wherever it is on that screen: the window switcher, its hint
  "No windows open", the question on an empty desktop, and the picture of something I drag (on any screen); an X11 program's menu or
  tooltip only where it lies over a pop-up or a card. The half second starts when that is gone.
- **A reply is sent on the same terms**: Enter in a question's reply field, and Send, do nothing within that half second. What I
  typed stays in the field, and the next Enter sends it.
- **A question that something of the panel's own lies over takes no press**: a menu, a card, the shortcuts, the volume, a screen's
  number, also when it hides only a part of the question or lets clicks through. When that goes or gets smaller the half second
  starts again. The compositor does its part: a press goes to what is on the screen at that place, also when that came there under
  a mouse at rest ([COMPOSITOR.md](COMPOSITOR.md), "The pointer and touch"). An auto-hidden taskbar that comes out or goes leaves
  the pop-ups as they are, also what is being typed into one.
- **A question whose text goes on changing** (a copy that counts, with Pause and Cancel) can be answered all the same. A new title,
  another app name and other buttons always start the half second again. So does a new text, but not one that keeps changing: after
  three changes with less than two seconds between them, those that follow as fast start nothing, until the text has stood still for
  two seconds. They are counted on under a new title: a copy that names each of its files there can be answered half a second after
  the name changed. A change of the text alone makes no sound, leaves the question in its place in the list with its time, and does
  not bring back a pop-up that I closed.
- **Putting it away** answers nothing, so the x, a group's x and Clear all wait for the question's place alone, never for what it
  says.
- **A question belongs to the program that asked it.** While that one is there and the question waits, another program's
  notification with the question's number (`replaces_id`) becomes one of its own with a new number, and its `CloseNotification`
  does nothing. The signals about the question go to the program that asked and to nobody else. A program that ended and asks again
  at once with its old number does replace its question: when the number is another connection's, the panel asks the bus whether
  that one is still there (0.3 s at most, and without an answer the number stays taken). Everything else is as open as ever,
  since `notify-send -r` and `-p` come with a new connection each time: anyone can replace or close an ordinary notification and a
  question whose program is gone, and their signals are heard by all.
- **Only a button answers.** A click beside the buttons does nothing, on the pop-up and in the lists, unless the app said what it
  means (its `default` action).
- **The list shows its buttons**: in Fylgja's Notifications section, the right-hand pane and the Windows-style layout's notification
  centre, also when its app's group is folded. A button there does what it does on the pop-up.
- **There is always room for it in the list**, which opens at a question that waits and goes to a new one; once I turn the wheel or
  drag it, it stays where I put it. On a small screen or with large text the month makes way while a question waits, in the
  notification centre the whole calendar card if need be. For a notification that asks nothing the month makes way too, where not one
  would fit whole; then the date has a caret, and a click on it brings the month back over the list, and another
  folds it away again. On a screen too low even for that, as much of the question shows as fits, and a button that is cut off takes no
  press.
- **With the keyboard**: Super+N opens the list (the pane opens with the calendar). From Fylgja's section title Down goes to the
  first button, in the pane and the notification centre Down or Tab does. Left and Right move along a question's buttons and the
  caret of its row, Up and Down go to the next question or caret (above), Tab goes through all of them; the button has a ring in
  the accent, and Enter or Space presses it. A button that is out of view is not pressed: the list goes to it first. After an
  answer the keyboard is on no button, so Enter pressed twice does not answer the next question; the same when the app gives its
  question other buttons. Escape closes the list.
- **When nobody waits any more** the buttons go. The panel watches the program that asked on the bus (`NameOwnerChanged` for its
  name): when it ends, as the firewall's does when its five minutes are over, what it asked is an ordinary notification, kept in
  the list without buttons, and a pop-up that had its ordinary time goes. After a restart of the panel or a sign-in no kept
  question has buttons: who waited is not written down, as the panel could not tell whether that program is still there.
- **Two of the three pop-ups at most are questions**, so the third place is always there for everything else, the security
  monitor's warnings among it. A further question waits its turn in the list and slides in, with its sound, when a place is free,
  the one that waited longest first. A critical notification comes before them all. On a screen too low for three the second question
  makes way as soon as something else comes, and is back, without a sound, when that is gone.
- **Over a full-screen window** a question pops up with its sound, but only for the ordinary 7 s, or not at all any more when it was
  up longer before the window went full screen. What counts is the pop-ups' own screen and the window in front in their corner,
  whichever screen has the keyboard. Once that one is not full screen any more (the film ended, its window was minimized or closed,
  or I went to another desktop) the question is back, without a sound, if it still waits. Meanwhile I can answer it in the list:
  Fylgja, the pane's calendar and the notification centre open over a full-screen window by their key, take the keyboard, and stay
  until I close them. The bar, the dock and the taskbar stay away, so Fylgja is without its section titles there.
- **While something of the panel's own is open in the pop-ups' corner** the same holds: the notification centre and the pane, which
  have the buttons, quick settings, a menu or card that reaches there, the shortcuts. The question is back when it closes.
- **An app I mute** while its question is on screen, or pop-ups switched off, take the pop-up away; the question stays in the list.
- **Light**: while a question waits nothing is timed and the panel does not wake; the watch is a thread asleep on the bus, one for
  each program that asks. The compositor is asked what is full screen only as a question comes, and while one waits when a window, a
  desktop or a screen changed.
- Notifications with buttons and an expiry of their own, or the usual one, and those without buttons go after their time as
  ever, and show no buttons in the list.
- Screen readers find the buttons under the notification in "Kept notifications", each by its label with the app and the title,
  as long as it waits, also when the list is closed; a click there answers it, and the reader's focus follows the keyboard along
  them.
- Tested: the order, the places, the half second, the room and the keys in `packages/panel/src/notify.rs`, `centre.rs`, `wm.rs` and
  `a11y.rs`; over AT-SPI in `tests/a11y/panel_a11y.sh`; and end to end on the headless compositor with `notify-send` as the one who
  asks (`packages/compositor/tests/apps.rs`):
  - `a_question_stays_on_screen_until_it_is_answered`: also withdrawn, closed by the x, its program ended; the wake-ups of all the
    panel's threads counted. `a_question_is_its_askers_alone`: another program replaces it, closes it and listens, and its own
    starts anew. `a_reply_to_a_question_and_its_clearing_are_its_askers_alone`.
  - `one_press_answers_no_question_that_only_just_came_there` (clicks, taps and Enter over and over, on the pop-ups and in all
    three lists), `a_press_on_a_screen_that_does_not_show_the_question_answers_nothing` (dark, black, locked),
    `a_question_that_was_hidden_takes_no_press_at_once` (under a card, a list, a screen's number, the switcher and a pop-up),
    `a_reply_is_not_sent_to_a_title_that_only_just_came`, `a_question_stays_as_it_is_while_the_taskbar_comes_and_goes` (and a message
    that the pointer holds) and `a_press_is_for_what_is_under_the_pointer_now`.
  - `a_question_that_counts_is_answered_and_put_away` and `a_pointer_at_rest_holds_the_pop_up_it_is_on` (a finger and typing too).
  - `waiting_questions_leave_a_place_for_everything_else` and `a_warning_of_the_security_monitor_pops_up` (with two questions up).
  - `a_question_over_a_full_screen_window_goes_and_comes_back_after_it` (one screen and two, minimized, another desktop, the film's
    end), `a_question_is_answered_in_a_list_over_a_full_screen_window` (all three lists),
    `a_question_makes_way_for_what_the_panel_opens_in_its_corner` and `a_pop_up_is_in_front_of_the_dock_that_comes_out_over_a_film`.
  - `a_waiting_question_has_room_in_every_list` (1366x768 with text at 150 %, 1920x1080 at 175 %, and a screen too low for it).
  - `a_question_is_answered_in_the_notchs_list` and `a_question_is_answered_in_the_list_at_the_right_edge` (mouse, keyboard, its
    program ended, other buttons given, the panel restarted, the light and the high-contrast colours).
  - `a_click_beside_a_questions_buttons_does_nothing` and `a_question_stays_in_the_list_without_its_pop_up` (its app muted, pop-ups
    off, a list full of questions, which refuses one more).

  A debug build of the panel reads the 7 seconds, the half second and the second that the list's file waits from
  `YGGDRASIL_PANEL_TOAST_MS`, `YGGDRASIL_PANEL_SEEN_MS` and `YGGDRASIL_PANEL_SAVE_MS`, so that these tests need not wait them out; a
  release build never looks.

## Full screen, and what always shows
While a full-screen window (a game, a video) has the focus, a new notification goes to the list without a pop-up and without its
sound, and a pop-up still on screen when the window goes full screen is put away. Leaving full screen shows nothing old: what came
meanwhile is in the list and in the unread count. There is no switch for it.

One rule (`NotifyRules::pops_up` in `packages/yggdrasil-conf/src/notifyrules.rs`) decides for Do not disturb (Focus with it), the
quiet hours, a full-screen window and muted apps:

| | Do not disturb, quiet hours, full screen | a muted app |
| --- | --- | --- |
| **critical** (battery nearly empty, a security alarm) | shows | shows |
| **a question that waits for an answer** (the firewall's Allow / Allow all / Deny) | shows | kept only |
| anything else, also the panel's own question about a restart ("After an update", below) | kept only | kept only |

- **A question** is what the section above says. Buttons alone do not make one: a message's "Mark as read", a lone "Settings" or an
  offer to install something stays quiet. Before, a question was held back by Do not disturb and the quiet hours, and nobody saw
  that something waited. Over a window that is full screen on its own screen its pop-up goes after its ordinary time, to be back
  when full screen ends.
- **Several screens**: pop-ups come on the main display only. A full-screen window with the focus keeps it quiet whichever screen it
  is on, because the sound is heard and the pop-up seen beside a game on the other screen too. When I click a window on another
  screen, that is what I work in: pop-ups come as usual, also while the game or video stays full screen beside it (the bar
  and the dock follow the focus the same way). How long a question stays goes by the main display alone (above).
- Tested: the rule in `notifyrules.rs`, what counts as a question in `packages/panel/src/notify.rs`, and end to end on the headless
  compositor (`packages/compositor/tests/apps.rs`) with two screens, a full-screen stand-in window and a stand-in player
  (`a_full_screen_window_keeps_notifications_quiet`), and with the main display chosen anew
  (`pop_ups_go_to_the_main_display_chosen_in_settings`).

## Replying from a pop-up
Chat apps (through libnotify or Electron) can ask for a reply typed into the notification: they offer the action `inline-reply`,
and may give the field's grey text in the hint `x-kde-reply-placeholder-text`. The service lists `inline-reply` in
GetCapabilities, which is how such an app knows it may.
- The pop-up of such a notification shows a one-line **reply field** with a **Send** button along its bottom (the app's other
  buttons stay above it). The field shows the app's grey text, or "Reply".
- A pop-up takes no keyboard by itself. Clicking the field gives the pop-up the keyboard: the field gets a purple outline and a
  caret, and what I type goes there (Backspace, held keys repeat). **Enter** (or Send) sends it: the app gets
  `NotificationReplied(id, text)`, then `NotificationClosed(id, 2)` (dismissed by the user), the pop-up goes, and the keyboard
  goes back to the window that had it. **Escape**, or a click on a window, leaves the field and sends nothing; what was typed
  stays in the field until the pop-up goes. An empty field sends nothing.
- The pop-up stays on screen while I type into it.
- Light: the field asks the compositor for the keyboard only while I type into it (`on_demand`; taken at once with a moment of
  `exclusive` on the click, as the click itself came before the pop-up asked), and nothing is timed while it waits; the caret
  does not blink.
- Screen readers find the field as a text field, "Reply to APP", with the app's grey text as its description, and "Send reply"
  beside it; a reader's click on the field puts typing there.
- Tested: the pure parts in `packages/panel/src/notify.rs` (the action and hint, typing, what is sent, the signal's arguments,
  where the field is drawn), the screen reader's view in `a11y.rs`, and end to end on the headless compositor
  (`a_reply_typed_into_a_notifications_pop_up_goes_to_its_app` in `packages/compositor/tests/apps.rs`): a notification with
  `inline-reply` sent over the test's own session bus, the field clicked, a reply typed, and `NotificationReplied` with that text
  heard on the bus before `NotificationClosed`; the keyboard back on the window that had it; Escape and a click on the window
  sending nothing; the panel not waking while the field waits.

## Answering from a list
A notification that went into the list still takes an answer (YGG-248): in Fylgja's Notifications section, the right-hand pane and
the Windows-style layout's notification centre its row has the app's buttons and, for a chat, the reply field with Send.
- **As long as the app is there.** The panel remembers which program sent it and hears when that one leaves the bus (one sleeping
  thread for each such program); its buttons and field go then, and the notification stays. After a restart of the panel nobody is
  known to listen, so there are none either.
- Of several from one app the rows show them once the group is opened out; a waiting question shows them folded as well.
- **Keys:** Down or Tab goes to them as to a question's (to a question first, else to the first in view), Enter on the field starts
  typing, Enter sends, Escape stops typing and leaves the text, Tab goes on. A click on the field does the same as Enter, and keeps
  the notch open when it was only there for the pointer.
- What was typed stays while the notification does, also when the app changes it.
- Tested: `a_chats_buttons_and_reply_field_are_in_the_list` (notify.rs) and, over the test's bus in all three lists,
  `a_chat_is_answered_in_every_list` (`packages/compositor/tests/apps.rs`).

## When a drive is nearly full
The panel tells me before a drive is full (`packages/panel/src/lowspace.rs`): "The system drive is nearly full", "28.9 GB of 466 GB
left.", with the button **Free up space**. It opens that page in Settings > General > Storage when my home folder is on the drive,
and Storage itself for another drive; a click on the notification does the same.
- **Once.** It comes when a drive falls under 10 % free, and again only after more than 15 % of it was free. What was told is kept
  in `~/.local/state/yggdrasil/low-space.json`, so signing in or a panel restart does not tell it again.
- It is an ordinary notification: Do not disturb, quiet hours and the switch for "Storage" under Pop-ups by app keep it from
  popping up, and it waits in the list.
- **When hardly anything is left** (under 3 %, or under 3 GB on a drive that is under 10 %) one more comes, "Running out of space".
  It is critical, so it pops up through Do not disturb. It comes again when the drive had over 10 % free in between. On a drive
  under 30 GB, such as a Raspberry Pi's 32 GB card (29.8 GB), 10 % is already under 3 GB, so this one is the only one.
- **Which drives:** the ones with the system and my home folder, whatever they are, and every other one that stays in the
  computer: not a stick, a card, a USB or Thunderbolt drive, a mounted disc image or a partition under 7.5 GB such as `/boot`. Never
  one that cannot be written to, nor a network or cloud mount. A btrfs drive counts once, however often it is mounted; an
  encrypted drive counts as the drive it is on. A drive is named after the folder it is opened at, which has its label; one
  without a label is "Another drive".
- **Light:** the one look every ten minutes the panel made before for the system and home folders, one `statvfs` for each drive;
  nothing is scanned. During a game it looks at nothing (docs/GAME_TIME.md).
- Tested with made-up drives in `lowspace.rs` (the limits, once, the restart, the drives chosen, one read each, none during a
  game, Do not disturb), and on the headless compositor with the test's own bus
  (`a_nearly_full_drive_is_told_once_and_its_button_opens_storage` in `packages/compositor/tests/apps.rs`): the pop-up at
  sign-in, its button, and no pop-up at the next sign-in.

## In an older version
When the computer was started into a restore point, from the boot menu or with **Restart into…** in Settings > Restore points, nothing
else on the screen says so. So the panel does after the sign-in (`packages/panel/src/older.rs`): "You're using a restore point", the
day it is from, that my files are kept, and that changes to apps and system settings are lost when I restart. Where the home folder is
part of the layer in memory, it begins with that: everything is lost then, my files too. That the restart goes "into your normal system"
is said only where the boot loader makes that certain. All of it fits on the pop-up, whatever the font and the text size
(`older::the_notice_is_never_cut_off` measures it).
- It stays on screen until it is answered, and comes once in a session. **Restart** is the start menu's, with its countdown.
  **Later** closes it. A click beside the buttons does nothing. Settings > Restore points says the same as the notice.
- The notice comes from the panel of the older version. A restore point from before this version of Yggdrasil has none that knows of
  it, so there it does not come, and Settings there does not say it either.
- The list of notifications is in the home folder, which the normal system has too. A notice left there goes when the panel starts.
- The day is written as my region writes it. Where the operating system does not say when the restore point was taken
  ([INTEGRATIONS.md](INTEGRATIONS.md), "recovery"), the notice leaves it out.

![The notice in an older version](../assets/screenshots/older-version.png)

## After an update
The panel says what an update left for me to do (`packages/panel/src/updated.rs`), as "Software update". Each of the three goes by
itself once it is over. Agora's Updates page says the same for as long as it is so ([MARKETPLACE.md](MARKETPLACE.md), "What the last
update left to do"), and **Show in Agora** on the first two opens it.
- **An update that has to be repaired before the next restart.** The operating system leaves a note when an update went wrong in that
  way ([CONTRACTS.md](CONTRACTS.md), `/run/labyrinth-update-problem.json`): "Your computer might not start again", "An update
  didn't finish", or any other title. Every note is told so, except one that says itself that this computer starts all the same. It comes as a
  critical notification as soon as that update has ended, and again at each sign-in until it is repaired. It begins with "Don't
  restart or shut down yet." and the command that repairs it, since a pop-up shows three lines; the note's own text follows. It stays
  on screen until I close it or it is repaired, also behind the lock screen. Closed with its x it stays in the list, with its button.
- **Some start-up files are not finished**, and the note says that this computer starts without them: an ordinary notification, once,
  with "You can still restart." and the command that makes them. The operating system writes that note anew some seconds
  after each start, for as long as it is so: the panel waits up to 10 minutes after a start before it takes a missing note for the end
  of it.
- **"Restart to finish the update"**, a question with **Restart** and **Later**. It comes once for each running kernel that is not
  the installed one any more, and for each new NVIDIA driver: programs that need the graphics card may not start while the loaded
  driver is another version than the installed one. After a new kernel this computer simply keeps running the old one, and the question
  says that I can finish my work first. When something of it changes, such as the repair of the unfinished files that had to come
  first, what is left is asked in its place. Restart does what it does in the start menu: the countdown, which can be cancelled, then
  every program is asked to close. It does not come while the first of the three is there, which that restart might not come back from,
  and it is taken back when that note comes.
- **This question can wait**, unlike an app's: Do not disturb, quiet hours and a full-screen window keep it from popping up. It is in
  the list then, with its buttons.
- **Nothing new during a game or while an update runs.** It is tried again every 5 minutes in a game and every 15 seconds in an
  update, and no restart is proposed before the last step of a job of Agora's, which can go on long after the packages are
  installed. When the system does not say whether an update runs, only the critical one comes: an update may have broken what would
  answer.
- **What was said is kept** in `~/.local/state/yggdrasil/update-notices.json`, so signing in or a panel restart does not say it again
  (but for the critical one). It counts as said once it is in the list. After a panel restart the question is an ordinary row in the
  list, as every question is.
- **Light:** nothing is looked at on a timer, but once a minute where the folders cannot be watched. The panel waits (inotify) for a
  file to come or go in `/run`, where the operating system's two marks are, or in `/var/lib/pacman`, where pacman's lock goes at the
  end of each transaction, and then reads five small files. So a lock that was left behind does not wake it again and again. It asks
  for a game and for a running update only when there is something new to say. The driver counts as new when its library came after
  the computer was started; a driver and a kernel that did not fit at the start already are no update.
- Tested with a made-up computer in `updated.rs`, with made-up files in `packages/yggdrasil-conf/src/restart.rs` and `hold.rs`, and on
  the headless compositor (`what_an_update_left_to_do_is_said` in `packages/compositor/tests/apps.rs`).

## Critical alerts from before the sign-in
A critical alert raised while this account was not signed in pops up at the next sign-in (YGG-536): one as itself, with "from
earlier" in its title; several as one, "3 critical alerts from earlier", which opens Settings > Security > Heimdall. Warnings and
the rest stay in Heimdall's list there, as before.
- **Once.** The panel keeps which critical alerts this account knows in `~/.local/state/yggdrasil/security-alerts.json` (hashes, no
  words of theirs). A restart of the panel or the compositor, or the next sign-in, does not announce them again. An alert is
  written down there only after the notification list has kept it: when the panel ends in between, it is announced again.
- **A new alert is never silent because its words are known.** Heimdall raises some alerts again each time it starts: those about
  something that is still there (an installed remote-access tool, a hidden process). They say since when (`fields.since`,
  Heimdall's docs/CONTRACTS.md), so one I was told of stays silent, by whatever clock, while I am signed in and at the next
  sign-in. Every other critical alert is known by its words and its time: a watched file that changes twice pops up twice. A
  Heimdall from before 2026-12-23 does not say since when, and what is still there then pops up again after it restarted: once
  too often is less harm than never. Warnings are known by their words, as before, until the panel ends.
- **Many at once:** at most five notifications come from one reading, critical ones first. With more than five critical ones, the fifth
  is "3 more critical alerts" and opens the same page. None is taken as known that no notification told of.
- **The very first start** (no file yet) announces nothing: what is there then is taken as known. So does switching the pop-ups on
  after they were off since the sign-in.
- **Settled ones stay silent** at the sign-in: an alert that is no longer in Heimdall's list, and one about a file that Heimdall held
  and I decided about since (`GET /v1/quarantine`): given back (`released`), or confirmed as malware after the alert (`immune`). A
  later alert about that malware pops up: it is back. So does one about a file that still waits for me (`held`, `suspect`), or that
  ClamAV knows (`reference`): Heimdall can write that by itself, so I may not have looked. Heimdall has no "done" for its other
  alerts.
- **The file itself** is read only when it is a plain file of at most 64 KB; a link, a pipe or a damaged file in its place counts as
  nothing known, so all is announced once more.
- Heimdall keeps its list in memory (the last 500 alerts). What it raised before the computer or Heimdall itself was restarted is
  not in it any more, so it cannot pop up afterwards; it is in Heimdall's log.
- Tested in `packages/panel/src/notify.rs` with made-up alerts, and on the headless compositor with a stand-in for Heimdall's API
  (`critical_alerts_from_before_the_sign_in_pop_up_once` in `packages/compositor/tests/apps.rs`).

## Known limitations
- The keyboard reaches a question's buttons in the list, not on the pop-up, which takes no keyboard.
- A pop-up has three lines of a text at most and no caret: the rest is in the list. Of a text longer than 1,000 characters the
  rest is not kept; only a warning that names a great many packages gets that long.
- On a screen with room for only one pop-up a question that waits holds it: then only a critical notification comes before it, and
  everything else goes to the list alone.
- An open row that goes on below the list's foot is cut off there; only the notification centre has a small arrow that says so. Over a
  taskbar at the bottom that one grows upward as a row opens, so the caret does not stay under the pointer.
- While I read further down in a list a new notification comes above what I see, without a sign of it there; its pop-up shows as ever.
- An X11 program that keeps a window over a question, even one that nobody can see and that lets clicks through, keeps the question from
  being answered at that place. That is on purpose: the panel cannot tell what such a window shows.
- AccessKit does not hand a button's expanded state on to screen readers on Linux yet, so the caret says it in its name.
- An app that sends a question over a connection it closes at once (a script with `gdbus call` or `busctl call`) cannot hear the
  answer there: its pop-up goes after the ordinary time, and the list shows no buttons.
- A question kept from before a restart of the panel has no buttons, also when its program still waits.
- With 200 questions waiting in the list a further one is not kept, and its app is told that it was closed.
- A warning from an earlier session can show again when Heimdall restarts and raises it once more while I am signed in.
- A program that runs as me can write or delete the file of the known alerts, and so keep an alert from before the sign-in silent (not
  one that comes while I am signed in, which it cannot name in advance). It is in Settings > Security > Heimdall all the same.
- A notification sent while I am signed in on a text console alone (no desktop session) is neither shown nor kept: the panel,
  which keeps them, runs only in a graphical session.
- A drive on USB that never leaves the computer (a backup disk) is not looked at: it cannot be told from a stick.
- With not a byte left on the drive of the home folder, what was told cannot be written down, so the critical notification comes
  again at the next sign-in. A drive opened at another folder than before is told once more.

## The Windows-style layout's notification centre
The taskbar's date and time button carries a bell with the unread count; it, and Super+N, open the notification centre beside
the taskbar: these notifications grouped by app, Clear all and Do not disturb, the calendar, and Focus (Do not disturb for a set
number of minutes that ends by itself; its end is `notify_dnd_until` in panel.conf). See [PANEL.md](PANEL.md), "The Windows-style
layout".

## Quiet hours and pop-ups by app

Settings > Appearance > Notifications: **Quiet hours** (a daily stretch, e.g. 22:00 to 07:00, with no pop-ups, as Do not disturb) and
**Pop-ups by app** (a switch for every app that has sent a notification; a muted app's notifications are only kept in the
Notification Center). A critical notification always pops up, so muting an app never hides a security alarm or a low battery
("Full screen, and what always shows", above, has the whole rule).
The rules are `~/.config/yggdrasil/notifications.conf` (`yggdrasil_conf::notifyrules`), read by the panel at each notification
and when they change, for the pop-ups on screen; the apps seen are in `~/.local/state/yggdrasil/notification-apps`.


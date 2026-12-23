# Notifications

Yggdrasil's own notification service lives in the panel (`packages/panel/src/notify.rs`).

## What it does
- Serves `org.freedesktop.Notifications` (Notify, CloseNotification, GetCapabilities, GetServerInformation, and the
  NotificationClosed / ActionInvoked / NotificationReplied signals). Any app that uses `notify-send` or libnotify just works.
- Keeps up to 200 notifications in `~/.local/state/yggdrasil/notifications.json` until you open or clear them (they survive a
  panel restart or a reboot).
- Shows them **grouped by app, the groups ordered by their newest notification**. A group with more than one has a count badge;
  clicking it opens it out to list them all (newest first); clicking again folds it. Clicking one notification (or a group of one)
  **goes to the app**: it sends the app its `default` action (apps like chat and mail clients use that to open the right
  conversation or message), then brings the app's window forward, or starts the app. The notification is then removed.
- **Pop-ups**: a new notification slides in at the bottom right of the main screen for 7 s (14 s if critical, and it stays while the
  pointer is on it), counted from when it is first drawn, so one that comes while the desktop starts is seen; up to three stack.
  A question that waits for an answer stays until it has one ("A question that waits for an answer", below). Low-urgency ones
  skip the pop-up, and so do most while a full-screen window has the focus (below). Clicking the pop-up opens it; the x puts it
  away but keeps it in the list.
- **Security alerts** (Heimdall's, or any security monitor's: the OS's `security` integration, docs/INTEGRATIONS.md) arrive as
  notifications under its name (from its local API's `GET /v1/alerts/wait`, [PANEL.md](PANEL.md); warnings and critical by default).
  A blocked app that connected opens its page in Settings > Apps when clicked. What is already in Heimdall's list when the
  panel starts is not announced.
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
- **Buttons on pop-ups:** an app's own actions (besides "default", which is a click on the pop-up) show as up to three buttons on its pop-up (long labels are shortened to fit); pressing one tells the app (`ActionInvoked`) and removes the notification. The firewall's Allow / Allow all / Deny are such buttons. In the list only a question that still waits shows them (next section).
- **Do not disturb:** a switch at the bottom of the list and in Settings > Appearance > Notifications (`notify_dnd`). No pop-ups and no sounds while on, but for two kinds that would do harm unseen ("Full screen, and what always shows", below), which also stay when it is turned on while they are up; everything is still kept.
- **Unread badge:** a purple count beside the clock in the bar for notifications that arrived since the list was last looked at (Fylgja's Notifications section, or the pane, counts as looking). Click it to open the list. Kept in memory only.

## A question that waits for an answer
A question is a notification with two buttons or more that its app asked to keep until it is answered (`expire_timeout` 0,
`notify-send -t 0 -A ... -A ...`), as the firewall's Allow / Allow all / Deny, whose program waits up to five minutes. I can answer
it for as long as it is asked:
- **Its pop-up stays** until I answer it, close it with the x, or its app takes it back (`CloseNotification`). The x only puts the
  pop-up away: the question still waits in the list.
- **The list shows its buttons**: in Fylgja's Notifications section, the right-hand pane and the Windows-style layout's notification
  centre, also when its app's group is folded. A button there does what it does on the pop-up.
- **With the keyboard**: Super+N opens the list (the pane opens with the calendar). From Fylgja's section title Down goes to the
  first button, in the pane and the notification centre Down or Tab does. Left and Right move along a question's buttons, Up and
  Down between questions, Tab through all of them; the button has a ring in the accent, and Enter or Space presses it. After an
  answer the keyboard is on no button, so Enter pressed twice does not answer the next question. Escape closes the list.
- **When nobody waits any more** the buttons go. The panel watches the program that asked on the bus (`NameOwnerChanged` for its
  name): when it ends, as the firewall's does when its five minutes are over, what it asked is an ordinary notification, kept in
  the list without buttons, and a pop-up that had its ordinary time goes. After a restart of the panel or a sign-in no kept
  question has buttons: who waited is not written down, as the panel could not tell whether that program is still there.
- **More than three pop-ups**: ordinary ones never take a question's place. With three questions up, an ordinary notification is
  only kept in the list; a fourth question takes the oldest one's place, which is back as soon as there is room. A critical
  notification comes before a question the same way.
- **Over a full-screen window** a question pops up with its sound, but only for the ordinary 7 s, or not at all any more when it was
  up longer before the window went full screen. When full screen ends it is back, without a sound, if it still waits. The same
  holds while the pane or the notification centre is open: they lie over the pop-ups' corner and have the buttons.
- **Light**: while a question waits nothing is timed and the panel does not wake; the watch is a thread asleep on the bus.
- Notifications with buttons and an expiry of their own, or the usual one, and those without buttons go after their time as
  ever, and show no buttons in the list.
- Screen readers find the buttons under the notification in "Kept notifications", each by its label with the app and the title,
  as long as it waits, also when the list is closed; a click there answers it, and the reader's focus follows the keyboard along
  them.
- Tested: the order, the time and the keys in `packages/panel/src/notify.rs`, `centre.rs` and `a11y.rs`; end to end on the headless
  compositor with `notify-send` as the one who asks (`packages/compositor/tests/apps.rs`):
  `a_question_stays_on_screen_until_it_is_answered` (also withdrawn, closed by the x, its program ended, the panel's wake-ups),
  `a_question_is_not_pushed_out_by_ordinary_notifications`, `a_question_over_a_full_screen_window_goes_and_comes_back_after_it`,
  `a_question_is_answered_in_the_notchs_list` (mouse, keyboard, its program ended, the panel restarted) and
  `a_question_is_answered_in_the_list_at_the_right_edge` (the notification centre and the pane); and over AT-SPI in
  `tests/a11y/panel_a11y.sh`.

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
| anything else | kept only | kept only |

- **A question** is what the section above says. Buttons alone do not make one: a message's "Mark as read", a lone "Settings" or an
  offer to install something stays quiet. Before, a question was held back by Do not disturb and the quiet hours, and nobody saw
  that something waited. Over a full-screen window its pop-up goes after its ordinary time, to be back when full screen ends.
- **Several screens**: pop-ups come on the main display only. A full-screen window with the focus keeps it quiet whichever screen it
  is on, because the sound is heard and the pop-up seen beside a game on the other screen too. When I click a window on another
  screen, that is what I work in: pop-ups come as usual, also while the game or video stays full screen beside it (the bar
  and the dock follow the focus the same way).
- Tested: the rule in `notifyrules.rs`, what counts as a question in `packages/panel/src/notify.rs`, and end to end on the headless
  compositor with two screens, a full-screen stand-in window and a stand-in player
  (`a_full_screen_window_keeps_notifications_quiet` in `packages/compositor/tests/apps.rs`).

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

## When a drive is nearly full
The panel tells me before a drive is full (`packages/panel/src/lowspace.rs`): "The system drive is nearly full", "31 GB of 500 GB
left.", with the button **Free up space**. It opens that page in Settings > General > Storage when my home folder is on the drive,
and Storage itself for another drive; a click on the notification does the same.
- **Once.** It comes when a drive falls under 10 % free, and again only after more than 15 % of it was free. What was told is kept
  in `~/.local/state/yggdrasil/low-space.json`, so signing in or a panel restart does not tell it again.
- It is an ordinary notification: Do not disturb, quiet hours and the switch for "Storage" under Pop-ups by app keep it from
  popping up, and it waits in the list.
- **When hardly anything is left** (under 3 %, or under 3 GB on a drive that is under 10 %) one more comes, "Running out of space".
  It is critical, so it pops up through Do not disturb. It comes again when the drive had over 10 % free in between. On a drive
  under 32 GB, such as a Raspberry Pi's card, 10 % is already under 3 GB, so this one is the only one.
- **Which drives:** the ones with the system and my home folder, whatever they are, and every other one that stays in the
  computer: not a stick, a card, a USB or Thunderbolt drive, a mounted disc image or a partition under 8 GB such as `/boot`. Never
  one that cannot be written to, nor a network or cloud mount. A btrfs drive counts once, however often it is mounted; an
  encrypted drive counts as the drive it is on. A drive is named after the folder it is opened at, which has its label; one
  without a label is "Another drive".
- **Light:** the one look every ten minutes the panel made before for the system and home folders, one `statvfs` for each drive;
  nothing is scanned. During a game it looks at nothing (docs/GAME_TIME.md).
- Tested with made-up drives in `lowspace.rs` (the limits, once, the restart, the drives chosen, one read each, none during a
  game, Do not disturb), and on the headless compositor with the test's own bus
  (`a_nearly_full_drive_is_told_once_and_its_button_opens_storage` in `packages/compositor/tests/apps.rs`): the pop-up at
  sign-in, its button, and no pop-up at the next sign-in.

## Known limitations
- A reply is typed on the pop-up only: the kept list (Fylgja's section, the pane and the Windows-style notification centre)
  shows no reply field.
- The keyboard reaches a question's buttons in the list, not on the pop-up, which takes no keyboard.
- An app that sends a question over a connection it closes at once (a script with `gdbus call` or `busctl call`) cannot hear the
  answer there: its pop-up goes after the ordinary time, and the list shows no buttons.
- A question kept from before a restart of the panel has no buttons, also when its program still waits.
- Heimdall's alerts can show twice when Heimdall replays its session's alerts after a restart.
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
The rules are `~/.config/yggdrasil/notifications.conf` (`yggdrasil_conf::notifyrules`), read by the panel at each notification;
the apps seen are in `~/.local/state/yggdrasil/notification-apps`.


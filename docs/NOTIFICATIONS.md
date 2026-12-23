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
- **Buttons on pop-ups:** an app's own actions (besides "default", which is a click on the pop-up) show as up to three buttons on its pop-up (long labels are shortened to fit); pressing one tells the app (`ActionInvoked`) and removes the notification. Rendered and tested with `notify-send -A key=Label`; the click path itself was not exercised end to end yet. (This is the piece the future Allow / Deny prompts for apps build on.)
- **Do not disturb:** a switch at the bottom of the list and in Settings > Appearance > Notifications (`notify_dnd`). No pop-ups and no sounds while on, but for two kinds that would do harm unseen ("Full screen, and what always shows", below), which also stay when it is turned on while they are up; everything is still kept.
- **Unread badge:** a purple count beside the clock in the bar for notifications that arrived since the list was last looked at (Fylgja's Notifications section, or the pane, counts as looking). Click it to open the list. Kept in memory only.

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

- **A question** is a notification with two buttons or more that its app asked to keep until it is answered (`expire_timeout` 0,
  `notify-send -t 0 -A ... -A ...`). Buttons alone do not make one: a message's "Mark as read", a lone "Settings" or an offer to
  install something stays quiet. Before, a
  question was held back by Do not disturb and the quiet hours, and nobody saw that something waited.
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

## Critical alerts from before the sign-in
A critical alert raised while this account was not signed in pops up at the next sign-in (YGG-536): one as itself, with "raised
earlier" in its title; several as one, "3 critical alerts, raised earlier", which opens Settings > Security > Heimdall. Warnings and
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
- A reply is typed on the pop-up only: the kept list (Fylgja's section, the pane and the Windows-style notification centre)
  shows no reply field, as it shows no buttons either.
- A question's pop-up goes after 7 s as any other does (it stays while the pointer is on it), and the kept list has no buttons, so
  it can be answered only while the pop-up is there.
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
The rules are `~/.config/yggdrasil/notifications.conf` (`yggdrasil_conf::notifyrules`), read by the panel at each notification;
the apps seen are in `~/.local/state/yggdrasil/notification-apps`.


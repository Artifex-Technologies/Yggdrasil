# Notifications

Yggdrasil's own notification service lives in the panel (`packages/panel/src/notify.rs`). It replaced Plasma's (KDE is gone since 2026-10-24) and mako's.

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
  pointer is on it); up to three stack. Low-urgency ones skip the pop-up. Clicking the pop-up opens it; the x puts it away but
  keeps it in the list.
- **Heimdall alerts** arrive as notifications from "Heimdall" (polled from 127.0.0.1:8930; warnings and critical by default).
  A blocked app that connected opens its page in Settings > Apps when clicked. What is already in Heimdall's list when the
  panel starts is not announced.
- **Clear all** (and a small x on a group or a notification when the pointer is on it).

## Where it shows (Settings > Appearance > Notifications)
- Fylgja's **Notifications** section (replaces the old Apps section; the dock and Start menu already list apps).
- Or, with "Notification Center pane" on, a **pane down the right edge** that opens with the calendar (click the date): the
  calendar on top, the list below, flush with the screen edge.
- Settings: Pop-ups on/off; the pane on/off; Heimdall alerts: Off / Critical / Warnings / Everything (`notify_toasts`,
  `notify_pane`, `heimdall_alerts` in `~/.config/yggdrasil/panel.conf`).

## Taking over from mako (and, before 2026-10-24, Plasma)
Only one program can own the name `org.freedesktop.Notifications`. What decides it:
- **Plasma** is gone, so it no longer competes. (Under KDE its server lived in the notifications applet of Plasma's system tray,
  and `labyrinth-panel-mode on` removed those panels so Plasma let go of the name; that script no longer exists.)
- **mako** is still installed and ships a D-Bus *activation* file for the name in `/usr/share/dbus-1/services`, so an early
  notification could wake it. Labyrinth OS therefore ships a file that comes first,
  `/usr/local/share/dbus-1/services/org.freedesktop.Notifications.service`. Since 2026-11-14 it names the panel's own unit,
  `SystemdService=app-yggdrasil\x2dpanel@autostart.service` (the one systemd makes from the autostart entry), so D-Bus asks
  systemd to start the panel there: it gets the unit's drop-in (restart after a crash) and is the same panel the session's
  autostart and the crash recovery look after, never a second one beside them. dbus-broker passes the escaped name to systemd as
  written (checked with a test unit). Its `Exec=labyrinth-notify-activate` stays for a D-Bus daemon without systemd
  activation: it starts the panel if it is not running and waits until the panel owns the name. (A per-user copy in
  `~/.local/share/dbus-1/services/`, written by the old `labyrinth-panel-mode`, may still be there on machines that had KDE. It
  comes before the system's file and names `/usr/local/bin/labyrinth-notify-activate`, gone since labyrinth-tools moved it to
  `/usr/bin` (2026-11-11): every notification sent while the panel is down then fails to start anything (203/EXEC). No package
  owns it; delete it: `rm ~/.local/share/dbus-1/services/org.freedesktop.Notifications.service`.)
- The panel also asks to replace an owner that allows it and retries every 10 s.
- Tested on this machine: with the panel killed, `notify-send` started the panel through D-Bus and the notification landed. Not yet
  tested: a full fresh install from the ISO.

## Added 2026-10-16 (later)
- **Buttons on pop-ups:** an app's own actions (besides "default", which is a click on the pop-up) show as up to two buttons on its pop-up; pressing one tells the app (`ActionInvoked`) and removes the notification. Rendered and tested with `notify-send -A key=Label`; the click path itself was not exercised end to end yet. (This is the piece the future Allow / Deny prompts for apps build on.)
- **Do not disturb:** a switch at the bottom of the list and in Settings > Appearance > Notifications (`notify_dnd`). No pop-ups while on (critical ones still show); everything is still kept.
- **Unread badge:** a purple count beside the clock in the bar for notifications that arrived since the list was last looked at (Fylgja's Notifications section, or the pane, counts as looking). Click it to open the list. Kept in memory only.

## Replying from a pop-up (2026-12-01)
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

## Known limitations
- A reply is typed on the pop-up only: the kept list (Fylgja's section, the pane and the Windows-style notification centre)
  shows no reply field, as it shows no buttons either.
- Heimdall's alerts can show twice when Heimdall replays its session's alerts after a restart.

## The Windows-style layout's notification centre (2026-12-04)
The taskbar's date and time button carries a bell with the unread count; it, and Super+N, open the notification centre beside
the taskbar: these notifications grouped by app, Clear all and Do not disturb, the calendar, and Focus (Do not disturb for a set
number of minutes that ends by itself; its end is `notify_dnd_until` in panel.conf). See docs/DESKTOP.md, "The Windows-style
layout".

## Quiet hours and pop-ups by app (2026-11-07)

Settings > Appearance > Notifications: **Quiet hours** (a daily stretch, e.g. 22:00 to 07:00, with no pop-ups, as Do not disturb) and
**Pop-ups by app** (a switch for every app that has sent a notification; a muted app's notifications are only kept in the
Notification Center). A critical notification always pops up, so muting an app never hides a security alarm or a low battery.
The rules are `~/.config/yggdrasil/notifications.conf` (`yggdrasil_conf::notifyrules`), read by the panel at each notification;
the apps seen are in `~/.local/state/yggdrasil/notification-apps`. Not yet seen on screen.


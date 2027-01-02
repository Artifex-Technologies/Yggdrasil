# Screen watch

A graphics driver can stop answering for one screen: its picture stands still while the computer goes on. The screen watch writes
down which screen that was and since when, and offers to turn that screen off and on, or to restart. It does neither by itself,
since it cannot see whether something is unsaved.

It is off until you turn it on, for each account:

    systemctl --user enable --now yggdrasil-screenwatch

and off again with `systemctl --user disable --now yggdrasil-screenwatch`.

## What it does

The compositor leaves a note, `$XDG_RUNTIME_DIR/yggdrasil-compositor-stuck`, while a screen's frame does not come back from the
driver. The screen watch waits for that note. A screen counts as standing still when its frame has been missing for 12 seconds, its
session is the one shown, and the computer has been awake for half a minute.

| After | |
|---|---|
| 15 s | a line in the journal, and the screens, the time and the titles of the open windows in `~/.local/state/yggdrasil/screenwatch` |
| 30 s | a notice, "A screen is frozen", with **Turn off and on** (see below), **Restart** (the panel's own countdown, which can be canceled) and **Not now**. Only when the main screen works, as notices come there, and not while the session is locked |
| the screen is back | the notice goes, and the journal says after how long (a screen that was unplugged or switched off meanwhile: that it is not known) |
| the next sign-in | when nothing showed that it came back: one notice that says so and names Safe Mode. After an ordinary crash or power cut there is none |

After sleep, a switch to another terminal, or when the note goes stale, it writes down that it is not known how it ended.

## Turning the screen off and on

When the driver only lost a frame and works again, this brings the screen back, with every app still open. The driver is waited for
meanwhile, so everything may freeze for up to a minute, and HDMI or DisplayPort sound stops while the screen is off. The notice
offers it when one screen is frozen and the compositor would do it (`yggdrasil-compositor ctl outputs` says `again` at the end of the
screen's line), so never for

- a virtual screen, such as the one an iPad shows, or a screen that it keeps off
- a screen that a program records or streams (one screenshot is no recording)
- a copy of another screen, or the one it copies

It asks the compositor once for each press. If the screen is still frozen a minute later, or the compositor refuses, a second
notice says so and offers only the restart. After a try the button stays away for ten minutes.

## Looking from outside

    yggdrasil-screenwatch status

says for each screen whether its frames come, and what happened last. It works over SSH and on a text console, also while the watch
is off. A frozen screen might keep showing what was on it, even while the session is locked. Turn the monitor off.

The screen can also be brought back from there: turn it off and on (`yggdrasil-compositor ctl power NAME again`, or `off` and a
minute later `on` where that is refused; `status` gives the line, which names the source when the screen shows a copy of another),
switch to another terminal and back, or let the computer sleep. With a driver that has really stopped none of it helps: the
compositor then leaves that screen alone for thirty times as long as the try took, so that the others can be used, and the screen
stays in the note.

With every screen standing still, a short press of the power button still shuts the computer down in order. It can take a minute, as
the driver is waited for.

## What it misses

A compositor that hangs before it can write the note, and a screen that is dark although its frames are taken. Also one whose frames
the driver refuses at once instead of losing them: the compositor goes on trying, but the note does not name it. If that happens
after **Turn off and on**, the watch takes the screen for working again.

While nothing is wrong it is one blocking wait: no connection, no thread, nothing that comes round.

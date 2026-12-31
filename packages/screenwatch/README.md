# Screen watch

A graphics driver can stop answering for one screen: its picture stands still while the computer goes on. The screen watch writes
down which screen that was and since when, and offers a restart. It ends nothing by itself, since it cannot see whether something is
unsaved.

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
| 30 s | a notice, "A screen stands still", with **Restart...** (the panel's own countdown, which can be canceled) and **Not now**. Only when the main screen works, as notices come there, and not while the session is locked |
| the screen is back | the notice goes, and the journal says after how long (a screen that was unplugged or switched off meanwhile: that it is not known) |
| the next sign-in | when nothing showed that it came back: one notice that says so and names Safe Mode. After an ordinary crash or power cut there is none |

After sleep, a switch to another terminal, or when the note goes stale, it writes down that it is not known how it ended.

## Looking from outside

    yggdrasil-screenwatch status

says for each screen whether its frames come, and what happened last. It works over SSH and on a text console, also while the watch
is off. A screen that stands still may go on showing what was on it, also while the session is locked: switch the monitor off.

When the driver only lost a frame and works again, the screen can be brought back without a restart: switch to another terminal and
back, let the computer sleep, or switch that one screen off and on (`yggdrasil-compositor ctl power NAME off`, then `on`; `status`
gives the line, which names the source when the screen shows a copy of another). The driver is waited for meanwhile, so everything
may stand still for half a minute. With a driver that has really stopped it does not help: the compositor then leaves that screen
alone for thirty times as long as the try took, so that the others can be used, and the screen stays in the note.

With every screen standing still, a short press of the power button still shuts the computer down in order. It can take a minute, as
the driver is waited for.

## What it misses

A compositor that hangs before it can write the note, and a screen that is dark although its frames are taken.

While nothing is wrong it is one blocking wait: no connection, no thread, nothing that comes round.

# The panel: top bar, dock and taskbar

`yggdrasil-panel` (`packages/panel`) draws the desktop's top bar, dock, tray, start menu, calendar, notifications, wallpaper
and Fylgja ([FYLGJA.md](FYLGJA.md), [NOTIFICATIONS.md](NOTIFICATIONS.md)), or, in the Windows-style layout, one taskbar
(below). `yggdrasil-panelctl` sends it commands (for example `yggdrasil-panelctl quick-settings`); without one it lists them.

## The main display

The top bar is on every monitor; the dock only on the **main display**. That is the monitor at the top left until another is
chosen in Settings > Displays ("Make this my main display"), saved in `~/.config/yggdrasil/display.conf` by its make and model
(the port only decides between two alike), so it stays main on another port; when it is unplugged the top-left one takes over.
Notifications, the on-screen volume and the menus opened by a key follow it, and the compositor makes it X11's primary
monitor. The panel watches the settings folder (inotify) and the screens (Wayland events), so the dock moves at once. The login
screen shows its sign-in on the same display ([LOGIN_SCREEN.md](LOGIN_SCREEN.md)).

![The start menu: pinned apps, every app, search, and your name with the power choices](../assets/screenshots/start-menu.png)

![The calendar, from the date in the top bar](../assets/screenshots/calendar.png)

## When the bar is full

A small screen, large text or a busy day, and there is more to show than the bar has room for. Then its things get smaller or go
behind an arrow, one after the other, and none lies under the notch or over another. `packages/panel/src/barplan.rs` decides it,
for both halves of the top bar and for the far end of the taskbar.

What gives way on the right, first to last, and of a kind the one furthest from the clock first:

1. The tray's icons go behind the arrow. (One that its app keeps hidden is always there, and so is any past the eighth.)
2. The bar add-ons that have an icon lose their text.
3. The add-ons go behind the arrow, those that ask for attention (red) after all others.
4. Proton VPN loses its country, then Bluetooth goes, then Proton VPN, then the network.
5. The clock loses its date, then the battery its number.

The time, the number of unread notifications and the signs (a shared screen, [INTEGRATIONS.md](INTEGRATIONS.md), "The screen
sharing item") never go. Only a narrow screen with large text comes to the end of this list: there the battery goes behind the
arrow too, and a sign shows its picture without the word.

On the left the name of the app in front goes first. Then the desktops become one button with the number of the current one: a
click on it lists them all, with **New desktop** at the end, and a right click opens the current desktop's menu.

**The arrow** is there only while something is behind it, and wide enough for a finger. It has a red dot while an add-on
behind it asks for attention, and an amber one while one warns. A click opens the list: each row has the icon, the name and, for
an add-on, its text, and a click on it does what a click on the bar does. An add-on's card and an app's menu then open at the
arrow. A second click on the arrow, Escape or a click elsewhere closes the list. When there is room for everything again, the list
closes and the arrow goes.

**Lists, menus and cards have the keyboard** from the moment a press or a key opens them, a right click's menu too: Up, Down and Tab go
from row to row or from button to button, Home and End to the first and the last, Enter or Space presses what is lit or ringed, and
Escape closes. On an add-on's card what is typed goes to its text field. Only what a pointer at rest opens (the notch's small card, a
dock app's windows) and the calendar without the notifications under it leave the keyboard to the window in front. When another
window comes forward (Alt + Tab, a program that opens one), the open list closes and that window gets the keys. A click on another
button of the bar opens that one's list or card in the place of the open one. Tests (`packages/compositor/tests/apps.rs`):
`a_menu_and_a_card_take_the_keyboard_and_another_press_opens_the_other`,
`a_window_that_comes_forward_gets_the_keys_from_an_open_list`.

**Nothing jumps.** A countdown has the room of the widest digits until it is over, so its neighbours stand still while it runs.
What went comes back only when there are 12 units to spare. And the room ends at the closed notch, also while Fylgja is open.
A countdown behind the arrow, or shown as its icon alone, wakes nothing: the clock goes by seconds only for one that is to be seen,
and no longer than until it is over.

**A tiling screen's bar** has the app's name and the clock, no add-ons, no Proton VPN, no tray and no arrow. The signs are at its right end.

**On the taskbar** the start button and the first four apps keep their room as long as something else can give way. The status
button (network, sound and battery) and the date and time button always stay; along the bottom or the top the second loses its date
when nothing else can go. A side taskbar shows an add-on's icon alone in any case, and the text of one that has no icon. The arrow
points to where its list opens.

Tests: `barplan.rs` (the order, every width from 800 to 3840 units, a countdown, the 12 units), `pills.rs` and `taskbar.rs` (the
drawn bar and the taskbar on its four edges, from 800 pixels on, text from 100 to 175 %, three sets of things: nothing under the
notch or over another, everything on the bar or in the list), `foldlist.rs` (the list) and, on the headless compositor by mouse,
finger and keys, `a_crowded_bar_keeps_the_sign_and_lists_the_rest`, `a_crowded_taskbar_keeps_the_sign_and_lists_the_rest` and
`a_tiling_screens_bar_shows_the_sign` (`packages/compositor/tests/apps.rs`).

With the keyboard, Win + B leads to the arrow (below). Known limitation: an add-on that has only a text, such as Agents, cannot get
smaller and goes behind the arrow at once.

## Apps and icons appear at once

An app installed or removed shows in the start menu, search and the dock at once, and so does a new or replaced icon: the
panel watches the app folders (every XDG data folder's `applications`, Flatpak's exports, `~/.local/share/applications`) and
the folders of the icon packs in use (inotify), and takes up a package's burst of files once it has been quiet for 0.5 s.
Folders that are not there yet (Flatpak before its first app) are waited for. Past the inotify watch limit the panel says so
once in its log and looks every 4 s instead.

The icons' files are looked up in one index of the packs' folders and drawn by up to two threads of their own
(`src/iconwork.rs`), never by the one that draws the panel: it waits at most 8 ms in a tenth of a second for icons that are
about to come (400 ms while the panel starts), draws a letter where one is still missing, and draws again, only what lacked it, when it is there. When
the folders change, each icon stands until its new one has come. The start menu's icons are drawn before it is opened. The threads
end after 5 s without work. A file that does not come (a home on a network drive that is away) keeps one of the two busy, and the
other goes on. On a computer with 100 apps the first start menu took 29 ms before this and takes 1.6 ms now (YGG-622, 2026-12-28;
`how_long_the_first_start_menu_takes` prints it).

## Which apps are listed

The start menu, its folders and its search list the desktop entries of `XDG_DATA_DIRS`, Flatpak and the person's own folder
(`packages/panel/src/apps.rs`), the folders in them too: Wine puts its apps into some.

- Two files of one id are one app: the person's own counts, then Flatpak's, then the system's. `Hidden=true` in the more important
  one takes the app away. A broken file is passed over, and so is an entry without a command.
- Two apps of one name are listed once when they start the same command. Otherwise both are there, with where each comes from:
  "Files (Flatpak)" and "Files (system)", or the program's name when the source is the same.
- Names are in the language of the session when the entry has them in it. A name in letters that no
  installed font has stays as it is for every language. The search finds an app by both names.
- An app is started on a thread of its own: a launcher that takes its time holds nothing up.

## Text in every script

The system's font has the letters of a few scripts only: Atkinson Hyperlegible has neither Greek nor Cyrillic, and few fonts have
Arabic, Hebrew or Chinese. Until YGG-621 the panel drew a box for each letter that was missing, in names, notifications and song
titles.

- **A letter that is missing comes from another installed font** (`packages/panel/src/letters.rs`). fontconfig names it the first
  time a letter of that script is drawn (about 10 ms), at most 40 times in each weight. The file is mapped into memory, so only
  what is drawn is read. Chinese, Japanese and Korean need a font such as `noto-fonts-cjk`; where none is installed the boxes
  stay, as they do for colored emoji. A font installed later is used at once (YGG-678).
- **Letters that join or stand on each other** (Arabic, Hindi, Thai, an accent by itself) are placed by HarfBuzz' rules
  (harfrust).
- **Arabic and Hebrew run from right to left**, numbers and Latin names between them do not (Unicode's rules, unicode-bidi). A
  name that is too long is cut at its own end, which is on the left there. The signs that only turn text round are passed over,
  so a file's name cannot seem to end in something else.
- **Latin text takes the way it always took**, letter by letter, and costs what it did. The last texts of other scripts are kept
  as they were set, up to 512.

The tests draw with two made-up fonts of plain bars (`packages/panel/tests/letters`), and look for the installed ones too.

## The wallpaper

The panel draws the wallpaper, and a picture for a large screen takes a while to make. Until YGG-586 the panel made it between two
draws: at every start and at every step of the slideshow the bar, the dock and the pop-ups stood still for half a second or
more. Now a thread of its own makes it (`packages/panel/src/wallpaper.rs`), and the panel shows it when it is there.

- **One thread for one picture file.** It reads the file once, however many screens there are (an SVG or a GIF, which resvg draws,
  once more for each size), makes the picture for each of them in the screen's own points (at a scale of 1.5 too, so nothing scales
  it a second time), and ends. The picture fills the screen and is cut evenly on the two sides that are over, as always, unless
  a text file beside it says otherwise (below).
- **What is up stays** until the new picture is there, and then it changes in one step. At the start nothing is up yet: the bar
  and the dock are there at once, over the compositor's own dark ground, and the picture follows. No other colour is shown first.
- **The newest choice counts.** Its picture is begun at once. The work on an older one is given up at the next row of the picture or
  the next 64 kB of the file, and the older one never shows. What a decoder does in one go is ended first (a WebP, a GIF, an SVG, the
  last step of a progressive JPEG: up to a second for a very large one); so that quick choices do not pile up, only one WebP is
  decoded at a time.
- **A file that cannot be shown** changes nothing, and the log says once which file and why: it is not there, it is broken or cut
  short, it is a folder or a pipe, it has more than 268 million points (2^28), or it is over 64 MB and neither PNG, JPEG nor WebP.
  It is tried again when it is chosen again and when the screens change. A PNG, a JPEG and a WebP are known by what is in the
  file, whatever its name; an SVG has to be called .svg, and a GIF needs an ending of any kind.
- **Memory.** There is one finished picture for each screen (20 MB at 3440x1440), and the compositor reads it where it is, so
  the panel copies nothing. It is kept, so a screen has its picture at once when it comes back or when the panel makes its surfaces
  again (a game ends). One that no screen shows any more goes when the next one is there; what the work itself takes (the whole
  picture as it was read, 72 MB for 24 million points) goes with the thread.

The scaling (`packages/yggdrasil-conf/src/scaler.rs`) is my own, in whole numbers, and the compiler turns its loops into the processor's
instructions for many numbers at once, on a PC and on a Raspberry Pi. When a picture gets smaller, each point of the screen is the
average of all that lies under it: thin lines stay even and a large photo does not look grainy. When it gets larger, it goes
through the filter it went through before (Mitchell and Netravali's) and comes out the same to one step of colour in 255. At the
screen's own size it is copied.

**A picture can bring a text file** with the same name (`himeji.txt` beside `himeji.png`): what it is called, what it shows, who
made it, and how it lies on a screen. [CONTRACTS.md](CONTRACTS.md), "A wallpaper's text file", has its lines, and
`packages/yggdrasil-conf/src/wallfacts.rs` reads it and works out the place of the picture. The panel, the notch's small
pictures, the lock screen, the login screen and the preview in Settings all go by that, so they show the same part of it.

- **The middle.** `middle` names the column that stays in the middle of a screen that is narrower than the picture, `middle_down` the
  row for one that is wider. Where the picture ends before that, it stops at its edge: nothing beside it is ever shown.
- **Painter's points.** A picture with `enlarge = whole` was painted point by point, and none of its points may get blurred. It is
  enlarged by a whole number wherever that costs no more than an eighth of its height or width besides what has to be cut
  anyway, and then each point is copied as it is: 860x360 points are four times as large on 3440x1440, three times on 1920x1080,
  four on 2560x1440, six on 3840x2160 and on an upright 1080x1920. Between two whole numbers (1366x768, 1600x900, 1920x1200) it
  is enlarged by the next one and averaged down to the size it needs, in one step: all points stay equally large, and only a
  point of the screen that lies on the border of two of them has a color of both. It never goes through the filter for photos.
  What counts are the screen's own points, at a scale of 1.25 or 1.5 too.

A picture without a text file looks as it always did, byte for byte. The text file is read with the picture, so a change in it
shows when the panel starts, or when the picture comes back after another one; choosing the one in use again changes nothing.

**A picture can go through the day** (YGG-612): its text file names a day file beside it (`day = himeji.day`), one drawing in twelve
lights with its lamps, and the sun and the moon of the real sky ([packages/daylight](../packages/daylight/README.md)). The
desktop then has the light of this moment at the place chosen in Weather, or in the main city of the time zone. Nothing is asked
over the network for it. For each picture I can choose another light in Settings: sunrise, day, sunset or night, and then
nothing runs after the one picture (`packages/panel/src/daywall.rs`).

- **When it changes.** With each picture the library says from when on a person could see a difference. The bar's clock ticks on the
  minute, by the wall clock, and asks whether that time has come: once a minute at most, and at once after a sleep, when the clock was
  set, when the time zone changed and when the weather's place was written. There is no timer for it.
- **Not while nobody sees it.** The panel does not make the next picture yet: it asks the compositor for a frame, and the answer comes
  only when a screen shows the wallpaper ([COMPOSITOR.md](COMPOSITOR.md), "A wallpaper and a lock screen"). Under a full screen
  window, on a screen that is off and behind the lock no new light is made, however long that lasts, and when the wallpaper is seen
  again the right light is there a moment later. (Another picture, chosen or put up by the slideshow, is made at once, seen or not.)
  While a game runs beside a wallpaper in sight, that wallpaper waits until the game is over; one that comes into sight during the
  game has its light once.
  A window without a full opaque area counts as see-through, and a maximized window leaves the wallpaper in sight around the bar
  and the dock, so it goes on there.
- **What it costs.** The same thread makes it, from one reading of the day file for all screens, and ends. No second picture is kept
  beside the one of each screen, and no day file stays in memory.
- **When something is wrong.** The day file is looked for beside the picture only: no path, no link, only an ordinary file of up to
  32 MB, for a PNG of the same size. With any other the still picture shows, with one line in the panel's log, and the file is
  looked at again an hour later.

**Light or dark, and the accent, can go with the picture** (YGG-614; Settings > Appearance > Match wallpaper). The accent is the one
in the picture's text file, or the color that the picture has most of: a clear color on a small part of it counts more than a pale
sky, and a few stray points do not count. Its lightness is moved, and its hue kept, until it stands out at 3:1 on the dark and on
the light ground of every color scheme and the text on it has 4.5:1 (`packages/yggdrasil-conf/src/wallcolours.rs`). A picture without color gives the
usual accent. The style is light while the sun is up and dark after sunset with a picture that goes through the day, and with the
slideshow; with a light chosen for the picture it is light for Day and dark for the others; any other picture counts as light or
dark by its own brightness.

- **When it changes** (`packages/panel/src/follow.rs`): when Match wallpaper, the picture, its light or the slideshow is chosen, when
  the panel starts, and at sunrise and sunset, for which there is one timer, by the wall clock, and only while the style goes by the
  sun. A thread works it out, and `ygg-theme` is run only when a value is another one. As with the wallpaper's own light, what comes by
  itself waits until a game is over, and what I choose does not.
- **By hand goes first.** Dark mode in quick settings, or Light, Dark or an accent in Settings, ends it for that one. A color scheme
  brings its own accent; Match wallpaper chosen after it takes the picture's again, and the scheme's other colors stay.

Measured on a 3440x1440 screen with an optimized panel: in the hour of the sunrise, a new picture each minute, it takes 23 ms of
processor time a minute for Himeji and 33 ms for Yakushima, at noon 12 ms and 20 ms, and two such screens cost no more than
one, for the picture is made once for each size. With a photo the panel holds 17.4 MB of memory, with Himeji 17.3 MB at first and
19 MB after twenty changes of the light and after four hundred; while a picture is made it is at most 41 MB, where the photo takes 60 MB.

The notch and Settings show the still picture in their lists, and so does the login screen.

My own wallpapers are in `packages/wallpapers`, twelve places in Japan (one of them imagined) of 860x360 points each, each with its day, and the package
yggdrasil-wallpapers puts them into `/usr/share/yggdrasil/wallpapers`, one of the folders of the built-in pictures. Which picture
a new account starts with is the operating system's choice ([INTEGRATIONS.md](INTEGRATIONS.md), "branding").

From the file to the finished picture on my PC, optimised build, in ms; the time on the clock and the processor's are the same,
for it is one thread:

| Picture | 3440x1440, before | now | 1920x1080, before | now |
| --- | --- | --- | --- | --- |
| PNG of few colours, 2560x1080 | 365 | 31 | 77 | 15 |
| photo, PNG, 2560x1080 | 398 | 60 | 105 | 42 |
| photo, PNG, 1920x1080 | 482 | 51 | 86 | 35 |
| photo, JPEG, 6000x4000 (24 million points) | 624 | 135 | 285 | 131 |

A JPEG of that size that keeps its colours in full (4:4:4) takes about 190 ms and one stored in passes (progressive) about a third of
a second: nearly all of it is the reading, which I do not do myself, and nothing waits for it.

All of the time before was the main thread's. Now a change of wallpaper costs that thread 1 to 2 ms.

With a screen of 3440x1440, over 40 large pictures one after the other, the panel stays at 17 MB resident (73 MB before) and the
compositor at 72 MB (92 MB before): there were three finished pictures for a screen, and now there is one.

Checked in `packages/yggdrasil-conf`: the scaler against a slow one that does the sums as they are written down, at whole and at
odd scales (`scaler.rs`), the text file and the place of a picture on thirty screens from 800x600 to 7680x4320 (`wallfacts.rs`),
and that each picture of the package has a complete one (`tests/wallpapers_package.rs`). In `packages/panel`: the thread with
files that are read when the test says so (`wallpaper.rs`). On the headless compositor
(`packages/compositor/tests/apps.rs`): `the_bar_and_the_dock_do_not_wait_for_a_wallpaper` holds the thread in the middle of its
work, and the dock answers the pointer all the same; `each_screen_has_the_wallpaper_in_its_own_points_from_one_reading`;
`a_picture_of_points_is_cut_around_its_middle_on_every_screen`; the wallpaper that goes through the day (`tests/apps/day.rs`), with a
time and a place of the test's own and its pictures counted: at noon, at sunset and at night, under a full screen window, on dark
screens, behind the lock, during a game and in a chosen light; the look that goes with the picture (`tests/apps/follows.rs`), with
the ygg-theme of this repository and its calls counted; and
`a_newer_wallpaper_overtakes_an_older_one_and_a_broken_one_changes_nothing`, which also looks at what is left afterwards: no
thread, no wake-up, one picture.

## A restart while programs are updated

Restart, Shut down and Log out ask first, with a countdown, and then `yggdrasil-logout` closes the programs and ends the
session. A computer switched off in the middle of an update may not start any more, so before it closes the first window it
asks logind whether a program holds the shutdown. Then it closes nothing yet, and a box says what is going on:

- **An update** ("Updates in progress", how far it is when the operating system says so, "Your computer will restart
  when the updates are finished."). When nothing has held for eight seconds the computer restarts by itself, so I can choose Restart and walk away. A
  notification says it at the start of those seconds, for when I went on working on another desktop. It comes once: when an
  update makes a pause between two of its parts, it comes in that pause and not again at the end.
- **Another program** that keeps the computer on is named in the title ("Waiting for Backup"), with its own words under it, cut
  short and without control characters. When several do, the title says how many, and the box names the first three.
- **An update that left something to repair** is the one case that does not go on by itself: that restart may be the one that
  does not come back. Labyrinth OS leaves a note while this computer may not start again or an update was cut short
  (docs/CONTRACTS.md), and the box shows the note's own title and text, with the command that repairs it on a line that can be
  marked and copied. It does so whenever I choose Restart, also long after that update. (A note can say of itself that the
  computer starts all the same. Then nothing asks.) When the repair begins, the box shows it as it shows any update, and when
  that has ended well the computer restarts, as I had chosen. **Restart anyway** needs no password there, since nothing holds the
  computer on.
- **Cancel** (or Escape) leaves everything as it is, for as long as the box is there; it goes right before the first window is
  closed. **Restart anyway** says what it can do to the computer, asks for an administrator's password, and goes past the hold;
  **Log out anyway** needs no password, since the system itself holds back no log-out. Restart, Shut down or Log out chosen
  again meanwhile takes the first one's place, also while the password is asked or the windows close. While other people are signed
  in, logind wants a second permission. polkit gives it to whoever sits at the computer; where an administrator made that
  stricter, its question comes before the windows close too.
- **A button counts for what the box named**, and for nothing else: this update, this copy, this note. logind is asked once more
  after the press, after the password, and when the windows have closed, also when it did not answer before. When something else
  is in the way by then, nothing goes past it: the box is back and names it. A click in the first 0.7 seconds of a box, or of new
  words in it, does not count either.
- **Logging out** waits for an update too, whoever runs it: one started from the desktop ends with the session, and while the
  graphics libraries are half replaced the login screen cannot start, so the screen would stay black. It also waits for my own
  programs that hold the shutdown, such as a copy. What the system itself is doing goes on without the session, so that is not
  waited for, and at the end the box only says "Ready to log out".

**A restart for a restore point** (Settings > Restore points, **Restart into…**) is `yggdrasil-logout reboot-once`. The restore point
was chosen for the next start before it. When that restart does not come about, because I cancel it or because logind refuses it,
the choice is taken back, so the older version does not come up at a start days later. That is so in Safe Mode too, and when I log
out, shut down or choose an ordinary Restart in place of it. Should the session end in the middle of that, the program that started
the session does it, or else the next session. A restart or a shutdown that goes past Yggdrasil may leave the choice:
`systemctl poweroff` in a terminal, or the computer's own power button once nothing holds the computer on any more. When programs
were changed while the restart waited, the restore point may have left the boot menu. So at the end the window says **Checking your restore point** instead of
**Ready to restart**. When it has left the menu, the computer is not restarted, no window is closed, and a notification says why. A choice made in another way stays when I cancel an ordinary restart, and Settings shows it
with **Cancel**.

**A panel that is started anew** does not end the wait. `yggdrasil-logout` leaves the panel's unit at its start: it asks my user
manager for a unit of its own, which ends with the session. The new panel knows nothing of the restart and does nothing for it, so
it happens once, and one that I cancelled stays cancelled. Where no user manager answers, the wait ends with the panel, as before.

**The computer's own power button** is logind's: it switches the computer off at once, or does what `HandlePowerKey` in logind's
settings says. While something holds the shutdown, logind refuses that without a word. So the compositor runs `yggdrasil-logout
power-button` for that key, and while something holds, the box comes that Shut down in the start menu brings (Restart's, when the
button is set to restart). In every other case the command does nothing: nothing holds, logind does not answer, the button is set to
something else, or another program has taken it over. On the lock screen the button still says nothing. After an update that left
something to repair nothing holds any more, so there logind switches off without the question.

Only logind's answer ends a wait, and only a whole one: a list that is cut short counts as silence. A logind that does not
answer within two seconds holds nobody up at the first look; once something held, silence is no end of it. After ten seconds the
box says that the system does not answer, and what it said last, and its button is the way out. The box is `yggdrasil-polkit
--wait`, so it is there without the panel, in Safe Mode, too; should it not open, a notification says the same and it is tried
again every ten seconds. It opens at the size my text size needs, and on a screen without that much room all of it is drawn
smaller, so both buttons are in sight; a text that is too long for it can be scrolled. When I change the text size while it is open
it grows to the right and down, and the compositor moves it so that all of it stays on the screen.

**A desktop that does not answer** (it hangs, or the computer is very busy) cannot say which windows are open. Then nothing ends:
after ten seconds without an answer a notification says so and the screen locks, as when a window stays open. An answer that
cannot be read counts as none. A desktop that ends by itself while the windows close is something else: no window is left to ask.
The computer then restarts or shuts down as I had chosen, or, if that comes too late, the login screen appears, with its own
Restart and Shut down.

An update that begins only after the session has ended is waited for on the console before the computer restarts
(`yggdrasil-compositor-session`). Any other program is given ten minutes there, and so is a logind that does not answer, from
its last answer on; then the computer stays on and the console says why. In the middle of an update silence ends no wait there
either. After ten minutes of it the console says how to get on: "The system isn't responding. If it stays this way and you're
sure the update is finished, hold the power button until your computer turns off." That is the only way that is certain: whether another
console or Ctrl+Alt+Del still works depends on what broke.

The console asks no question, since nobody may be there. When that update leaves something to repair, the computer stays on, and
the console shows the note and its command for up to twenty seconds before the login screen comes back. That screen's Restart
and Shut down show the note too, and ask ([LOGIN_SCREEN.md](LOGIN_SCREEN.md), "What stands in the way of a restart"). A restart
that I chose in spite of the note happens, also when something else holds it up for a moment first; only another update may leave
a new note, which counts. Safe Mode's menu on a text screen shows the note too, and restarts when I type yes.

**Sleep** and **Hibernate** are refused while something holds them. A notification says why, and nothing waits. The idle watch
and a closed lid lock the computer instead and try again every minute (`packages/idle/README.md`).

A hibernated computer has to start again, so **Hibernate** in the start menu shows the box too while there is something to repair.
What goes to sleep by itself has nobody to ask and only suspends then: the idle watch, and a closed lid without the hibernation
that would come later. A battery that is almost empty (5 %) is the exception: there both hibernate all the same, since an empty
battery ends the session for certain. The battery watch only ever suspends, so the note changes nothing for it.

On a system that leaves no such note, nothing here ever asks about an update; "Ready to restart" means that nothing holds any more, not
that the update went well.

Tests: `packages/compositor/tests/hold.rs`, `packages/session/tests/own_session.rs`, `packages/yggdrasil-conf/tests/hold.rs`, all
with a made-up logind and a made-up note.

## Only what changed is drawn

The processor draws the panel, so each picture counts, on a Raspberry Pi above all. When something happens the panel looks at each
of its surfaces (the bar, the dock, a pop-up ...) again, and it draws only those that would show something else
(`packages/panel/src/drawn.rs`):

- **Each surface has a key**: a number made of everything its picture is drawn from. When that is the number of the picture it shows,
  nothing is painted and nothing is sent. The function that puts it together stands beside the painter (`dock_key` by `paint_dock`):
  who draws from something new says so there. Large parts (the notifications, the apps) are in it as a number that is another one
  after every change. Where the pointer is, is not in it; the painters ask whether it is on a rectangle (`paint::over`), and the
  picture stays while the answers do.
- **The net under it**: in a debug build a picture that is not drawn is drawn all the same, on the side, and has to be the shown one
  byte for byte. A part that was forgotten in a key ends the panel there, with the surface's name and the first point that differs, in
  every test that comes by. `YGGDRASIL_PANEL_NET=off` puts it off where time is measured; a release build does not have it.
- **Movement follows the screen**: a surface that moves (the notch's slide, the circle around the pointer, the voice island) asks the
  compositor with each picture when the next one is wanted, and what the pointer lights waits for that too. Nothing asks once the
  movement is over. Its end goes by the clock, so it also ends on a screen that is off.

With `YGGDRASIL_PANEL_DEBUG` set, `busctl --user call org.yggdrasil.Panel /Panel org.yggdrasil.Panel.Debug Pictures` counts the pictures
of each surface.

## When the compositor is busy

Some things only the compositor knows: which screen has the focus, where the pointer is, which window is in front at a place, since
when a screen shows the desktop. Until YGG-815 the panel waited for each answer, up to two seconds a question, and drew nothing
meanwhile. Now it does not wait (`packages/panel/src/asks.rs`): the thread that listens to the compositor asks as well, one thing
after the other, and the answer comes back to the panel like any other event. There is no thread more for it, and nothing ticks.

- **The bar goes on with what it knew.** The desktops, and whether the bar and the dock make way for a full-screen window, stay as they
  were until the answer is there. An answer gets a minute. What is asked again and again (where the pointer is) is on its way once at most.
- **The network and Bluetooth do not wait for it**: they are read on another thread than the desktops, and each goes to the bar by
  itself. (The other way round, too: a slow bluetoothctl does not hold up the desktops.)
- **Which screen has the focus is one question.** The card that counts down to a restart, for one, waits for that one answer. If none
  comes in the minute, it is on the dock's screen.
- **What I asked for comes late, not never**: another desktop, the shortcuts, the spotlight on the pointer, the zones and the windows
  offered after them.
- **A press on a question answers it only once it is known how long it was in sight** ([NOTIFICATIONS.md](NOTIFICATIONS.md)). After ten
  seconds without an answer the press is forgotten.

Where the screens are the panel does not ask at all: Wayland says it by itself.

Tested in `packages/compositor/tests/apps/silent.rs` with a stand-in that keeps the compositor's answers back for more than five seconds:
the panel starts, shows a question and opens its list meanwhile.

## Proton VPN

While the Proton VPN app is installed (the package or the Flatpak), the bar shows a small shield between the network and Bluetooth,
and the taskbar beside the status button: with a tick and the country's two letters when it is connected, struck through when it is
not. Without the app nothing is there. The card under the pointer says it in words ("Proton VPN, connected, Switzerland"), and so do
the arrow's list and a screen reader. A click brings the app's window forward or starts it. Settings > Appearance > Top bar and dock
(or Taskbar) hides it.

**It says "connected" only when the server has answered** (`src/vpn.rs`). NetworkManager calls a WireGuard connection "activated"
before the server has said anything, and leaves it so while the computer sleeps. So the app's tunnel (`proton0`) must also have
received something: since it was made, since the computer woke up, since the network came back, and since the panel started. Until
then it is "waiting for its server". An OpenVPN connection of the app has no such tunnel; for it NetworkManager's word counts, as it
does for the app itself. Proton's kill switch is no connection. When the app's own tray icon says "disconnected" or "error", that
counts too; it never makes a connection out of none.

**The country** is shown only when the server's name says it for certain: `CH#12`, `US-NY#3`, `JP-FREE#1`, and with Secure Core the
second one, where the traffic comes out (`CH-US#1` is the United States). A connection with another name has none.

**It costs nothing at rest.** It is read on the thread that reads the network, after NetworkManager's signals. Only while the
server's answer is missing does the panel look at the tunnel's counter again, after a quarter of a second, half a second, a second
and so on, each time twice as long. Nothing is asked of Proton, and its files and the keyring are not read.

Known limitations: if the app's tray icon is not there, a server that refuses the connection or falls silent later, with the
network still up, is not noticed. On a computer where nothing uses the network, "waiting for its server" can stay for a while after
it woke up. Proton's command-line program without the app shows nothing. Other VPNs are in Settings > VPN.

Tests: `vpn.rs`, `proton_vpn_is_followed_by_networkmanagers_signals` in `status.rs` (a NetworkManager of the test's own, from the
kill switch through sleep to the end), `proton_vpn_is_there_with_its_app_and_says_the_country_once_connected` in `pills.rs` and, on the
headless compositor, `proton_vpns_state_is_on_the_bar_and_leads_to_its_app` (`packages/compositor/tests/apps.rs`).

## Idle when nothing happens

No timer ticks, no program is started, nothing is looked at. The panel's short timers run only during what they are for (a
held key, the dock's peek over a full-screen window, a drag to the notch, the dock's window list) and are dropped when it ends;
the clock wakes on the minute (every second only while seconds show), on a wall-clock timer armed each time for the first
minute after the time shown, and reads the time from that timer's own clock (`packages/panel/src/clock.rs`: time(2) reads a
coarser copy a kernel tick behind it, which kept the bar a minute late); the desktops, network, Proton VPN and Bluetooth are read again when
the compositor or NetworkManager and BlueZ signal a change; the add-ons, the volume, the brightness and what plays
([FYLGJA.md](FYLGJA.md), "What is playing") wait for theirs. A program the panel starts and leaves alone (an app, a
notification's sound) wakes it once, when it ends, to be collected (`packages/panel/src/started.rs`).
Measured headless (the compositor's `--headless`, a private D-Bus, voluntary context switches from /proc): all its threads
wake about 200 times a minute (about 100 with the screen-reader support off).
`the_panel_ticks_only_while_something_goes_on` (`packages/compositor/tests/apps.rs`) holds it there. What still wakes it:

- **The `blocking` crate's thread pool** (through zbus): its release 1.7.0 keeps an idle pool thread for good and wakes it
  twice a second, and AccessKit's (the screen-reader support) D-Bus connection starts one: 120 wake-ups a minute. Every
  package's lock file holds blocking at 1.6.2, whose idle threads end after half a second; a CI step (`checks.yml`) fails when a lock
  file holds 1.7.0. The hold stays until a release after 1.7.0 has the fix (upstream issue 83). Measured headless over a
  minute with an accessibility bus: 130 wake-ups with 1.7.0, 9 with 1.6.2; 14 with a screen reader on.
- **Security alerts**: the panel waits on the security monitor's `GET /v1/alerts/wait` (Heimdall's docs/CONTRACTS.md), which
  answers when an alert is raised: one request a minute while nothing happens. A monitor without that call is asked every
  few seconds. The first reading after the sign-in asks for the whole list, for critical alerts from before it
  ([NOTIFICATIONS.md](NOTIFICATIONS.md), "Critical alerts from before the sign-in").
- **How full the drives are**: one thread looks every ten minutes, at nothing while a game runs ([NOTIFICATIONS.md](NOTIFICATIONS.md),
  "When a drive is nearly full"): about 3 ms on my PC, nearly all of it the look for a game.
- **What an update left to do**: one thread waits for a file to come or go in `/run` and in `/var/lib/pacman`, and looks again by
  itself only while something waits: every 15 seconds for the end of an update, every 5 minutes for that of a game (once a minute where
  the folders cannot be watched) ([NOTIFICATIONS.md](NOTIFICATIONS.md), "After an update").
- **Night light** (yggdrasil-conf, shared with Settings) sleeps until the clock next changes the light (a turn-on or
  turn-off, each minute of a fade, the end of a hand switch, at most an hour ahead) on a wall-clock timer, or until the other
  program writes its files or the time zone changes (inotify); without a schedule it does not wake at all.

## The dock's parts, its size and its cards

The dock has three parts with a thin line between them: the pinned apps in their own order (open or not), then the open apps that are
not pinned, in the order they were opened, then the Trash. Where a part is empty there is no line, and an app that is not pinned leaves
with its last window. After a restart of the panel the open apps stand in the order in which the compositor lists their windows.

- **Dragging** (mouse, finger or pen) moves an app, and the gap shows where it goes. A pinned app moves among the pinned ones and stops at
  the line. An open app dragged over the line is pinned where it is let go; let go in its own part it goes back to its place.
- **It always fits**: when the icons do not fit along the edge (the bar takes from a side), they and the gaps between them get
  smaller together, down to 16 px. If that is not enough, the last of the open apps are left out, then the last pinned ones; the Trash
  stays. The room that the dock keeps free of windows is always that of the size chosen in Settings, so no window moves when an app
  opens; the shelf itself is drawn as thick as its icons need.
- **Icons grow under the pointer** (`dock_grow` in panel.conf, 150 % by default, 100 for off, 200 at most; Settings > Appearance > Top bar
  and dock > Dock): the icon under the pointer is the largest, its neighbors get less, and those three places away stay as they are. The
  shelf gets longer, not thicker, and the icons stand out of it towards the middle of the screen. The growth starts and ends over 130 ms and
  follows the pointer in between; at rest nothing is drawn. The place under the pointer stays where it is, so a click hits
  what is seen there. The room kept free of windows does not change. Nothing grows for a finger, while an app is dragged, or with Reduce motion or calm mode on.
- **The app's name** stands beside the icon as soon as the pointer is on it, on every edge, clear of the grown icon, and goes along from icon
  to icon (`dockname.rs`; "Trash" for the Trash). It goes when the window list or a menu opens and with the pointer; there is none for a
  finger or while an app is dragged. The icon that the keyboard has reached has it too. It grows with the text size.
- **Its cards** (an app's menu, the list of its windows) stand beside their icon, towards the middle of the screen on every edge, and
  stay on the screen. The pointer can cross from the icon to the card without closing it.

`packages/panel/src/dock.rs` works out where everything in the dock is, for the painter, the pointer and the cards; nothing else does.
Its tests go through sizes, lengths, scales and edges, and `packages/compositor/tests/apps/dock.rs` checks the dock on the headless
compositor.

A double click on an icon counts as one: it opens the app once, or brings its window, and does not put that away again. (With
several windows each click goes to the next.)

## The trash in the dock

The Trash sits at the end of the dock (the lower end on a side). A click opens it in Minos; a right click (or a long press) shows its menu:
**Open**, and **Empty Trash** while the trash holds something (it is not there while the trash is empty). Empty Trash shows
only a small pop-up with the question ("Delete N items permanently? This can't be undone.") and two buttons, **Delete permanently** and
**Cancel** (Cancel is chosen first: Enter and Esc cancel). It opens no Minos window: Delete permanently empties the trash and the icon turns
empty, Cancel deletes nothing. Emptying that takes longer than two seconds says how far it is, and a trash that cannot be used (its
folder is a link, or belongs to someone else) says why nothing was deleted. It works with no Minos open. The icon and its menu are about the home trash only: what was deleted
on another drive lies in that drive's trash, which Minos shows. The words follow the layout: in the
Windows-style layout it is the **Recycle Bin**, on the taskbar beside the tray, with **Empty Recycle Bin** (below).

## The keyboard on the pop-ups, the dock and the bar

**Win + B** (`yggdrasil-panelctl keyboard`) moves the keyboard to the newest pop-up when there is one, else to the dock or the taskbar, else to
the bar; again, it goes to the next of them. A ring in the accent colour is round what it is on.

| Key | What it does |
| --- | --- |
| Tab, Shift + Tab | the next or previous button, and from the last one on to the next part |
| the arrows, Home, End | another button of the same part |
| Enter, Space | presses it, as a click does |
| Menu, Shift + F10 | its menu, as a right click opens (an app in the dock, a desktop, a tray icon) |
| Escape | the keyboard goes back to the window that had it |

What can be reached is what can be clicked (`Surf::hits`), so a new button needs nothing of its own. A question (Allow, Deny) takes a
key on the same terms as a click: not before it could be read where it is. A pop-up stays for as long as the keyboard is on it, and a
dock or taskbar that hides comes out for it. A click on a window takes the keyboard back. A screen reader is told what the
keyboard is on. `barkeys.rs` says where a key leads; `the_dock_and_the_bar_with_the_keyboard_alone`,
`a_hidden_dock_comes_out_for_the_keyboard` and `a_question_is_answered_with_the_keyboard_alone` (`packages/compositor/tests/apps.rs`
and `apps/dock_keys.rs`) check it with the real panel.

## The dock with a finger

A tap is a left click (the app opens, comes forward or is minimized) and a long press (half a second) is the right click: the
app's menu (new window, close, App settings, keep in dock; the Trash's: Open, Empty Trash). A finger cannot rest on an icon the way the pointer does to list
the app's windows, so while the app runs its menu starts with **Show windows**, which opens that list (with the mouse too). An
app slid along the dock within that half second is dragged. `packages/panel/tests/touch.sh` checks
it on the headless compositor.

## The dock's auto-hide

Settings > Appearance > Top bar and dock > Dock > **Auto-hide** (`dock_autohide` in panel.conf, no by default; the panel follows
the file as it is written, no restart) does for the macOS-style dock what `taskbar_autohide` does for the taskbar, with the same
code (`check_dock_peek`, `add_autohide_edge`): the dock reserves no room, so a maximized window reaches the screen's bottom edge
(or its side, for a left or right dock) and the tiles of a tiling workspace grow with it. A strip one pixel thick along the
edge (`yggdrasil-dock-edge`) takes the pointer arriving there and brings the dock out over the windows, which stay as they
are; it goes 0.4 s after the pointer has left its reach (the dock's thickness, its distance from the edge and 24 px), and a menu
or window list it opened keeps it out. It slides out and back in a fifth of a second (`glide.rs`): only its surface's distance from
the edge changes, a step for each picture of the screen, and nothing is drawn anew. A pointer that comes back while it goes turns
it round where it is. With Reduce motion or in calm mode it is there, or gone, at once. While it is away nothing ticks: the strip waits for the pointer. Over a full-screen
window it comes back the old way, by the pointer pushed against the edge. `the_dock_auto_hides_and_the_tiles_follow`
(`packages/compositor/tests/apps.rs`) checks it on the headless compositor: the free room, the strip, the dock out and away
again, the tile's size, and no wake-ups while it is hidden; `what_hides_slides_out_and_back` and `a_dock_on_its_way_back_turns_round`
(`tests/apps/dock.rs`) check the slide on every edge of the dock and the taskbar, with and without motion.

## The Windows-style layout: the taskbar, quick settings and the notification centre

A second arrangement beside the macOS-style top bar and dock. **Choosing it**: Settings > Appearance > Layout, a card with a
small picture of each layout, or the installer's Appearance page for the new account ([INSTALLER.md](INSTALLER.md)); macOS-style is the
default. Settings then has a **Taskbar** page in the place of Top bar and dock (never both): Position (Bottom, Left, Right,
Top), Alignment (Left or Centre on a bottom or top taskbar, Top or Centre on a side one), Lock the taskbar, Auto-hide, Recycle Bin and its
background; the taskbar's own menu opens it (Taskbar settings). The choices are kept in `~/.config/yggdrasil/panel.conf`
(yggdrasil-conf): `layout = macos | windows`, `window_buttons = auto | left | right`, `taskbar_edge = bottom | left | right | top`, `taskbar_align = start | center`,
`taskbar_locked` (yes by default), `taskbar_autohide` (no by default) and `taskbar_bin` (yes by default), and the panel follows the file as it is written, so a
choice in Settings changes the desktop at once. In the Windows-style layout there is no top bar
and no dock: one taskbar along an edge of the main display (`packages/panel/src/taskbar.rs`), in Yggdrasil's look (the dock's
colour and opacity, rounded buttons, the accent), 48 px tall at the bottom or top and 64 px wide on a side, bigger with the text
size.

- **The start button's picture** (YGG-416; both layouts): the operating system's logo (`mark` in its branding, [INTEGRATIONS.md](INTEGRATIONS.md)), or a picture of one's own in its own colours,
  chosen in Settings > Appearance > Taskbar (or Top bar and dock) > Start button. `/usr/lib/yggdrasil/start-picture`
  (packages/settings-helpers) takes a PNG, JPEG, WebP or SVG of up to 32 MB and 50 million pixels, with little memory and time of its
  own, and keeps it whole in a square of at most 128 pixels as `~/.config/yggdrasil/start-button.png`. The panel follows that file at
  once and opens no other one; without it, or with one the helper did not write, the logo is there.
- **What it holds.** The start button and the apps (the dock's: pinned first, then the running ones), at its start or in its
  middle; at the far end the Recycle Bin, which works as the dock's Trash does ([above](#the-trash-in-the-dock); Settings can leave it
  out), the bar add-ons, the arrow with what there is no room for ([When the bar is full](#when-the-bar-is-full)),
  the tray's icons, the status button (the network's and the sound's icons, and a laptop's battery) and the date and time button:
  the time and the date in two lines (the short date on a side), written as my region does ("Fri Jan 1" or "Fri 1 Jan", `yggdrasil_conf::dates`, in the top bar too), and a bell with the count of unread notifications on it (a moon in its place
  while Do not disturb is on). The focused app has a lit button and a long accent line on the
  side toward the screen's edge, a running one a short line. Clicks are the dock's: focus, minimize, the next window; resting on
  an app lists its windows; a right click opens its menu ("Pin to taskbar" or "Unpin from taskbar"); a pinned app is dragged
  along the taskbar to another place. The date and time button opens the notification centre.
- **Beside it, on any edge.** The start menu, an app's menu and window list, the add-ons' cards, the tray's menus, quick
  settings and the notification centre open beside the taskbar at the button they came from (`taskbar::Hang`), kept on the screen; the start menu of a
  centred taskbar in the middle, as Windows 11's.
- **Windows 11's window buttons.** In this layout Yggdrasil's own apps draw Windows 11's minimize, maximize (restore while
  maximized) and close in the top right corner of their title strip (or the left one: Window buttons, under the layouts) instead of the traffic lights (`yggdrasil-ui`'s `chrome`),
  and so does the compositor for the programs it decorates ([COMPOSITOR.md](COMPOSITOR.md)); open windows change with the choice
  at once.
- **In front of every window**, and it reserves its thickness: a maximized window stops at it. Over a full-screen window it steps
  aside, as the bar and the dock do.
- **Its menu**: a right click on its empty part: Task Manager (only when it is installed), Taskbar settings (opens
  Settings > Appearance > Taskbar), the edges Left, Top, Right and Bottom (each with a picture of that edge, the current one
  ticked) and Lock the taskbar (ticked while locked), in the panel's menu look. **Locked** (the default) the taskbar is not
  moved at all: the menu has no edges and a drag does nothing. **Unlocked**, the menu's edges move it, and so does pressing its
  empty part and dragging toward another edge: the drop preview (its outline in the accent) shows on the edge the pointer points
  at (the screen cut along its diagonals, as Windows decides), and on release the taskbar moves there. The edge and the lock are
  written to panel.conf.
- **Auto-hide** (`taskbar_autohide`): the taskbar reserves nothing (windows fill the screen) and stays away; a strip one pixel
  thick along its edge takes the pointer arriving there and brings it out over the windows. It slides out and back as the
  dock does. It goes 0.4 s after the pointer has left its reach (its thickness and 24 px), and a menu or card it opened keeps it out; the start menu or the notification centre opened
  by a key brings it out with them. This is the dock's way back over a full-screen window (`check_dock_peek` in the panel, the same
  code): the pointer is looked at, every 100 ms through the compositor, only while the taskbar is out. While it is away nothing
  ticks: the strip waits for the pointer.
- **Quick settings** (`packages/panel/src/quick.rs`): a click anywhere on the status button opens it beside the taskbar, and so
  does Super+A (as Win+A; `yggdrasil-panelctl quick-settings`, the panel's `ToggleQuickSettings` on D-Bus), which closes it
  again; in the macOS-style layout Super+A opens Fylgja on its Controls section, that layout's quick settings. A
  right click on its battery opens the battery's card instead (the power mode and the charge limit, as the top bar's battery
  pill has them). Over it, while something plays, the card of what is playing (cover, title, artist, previous, play or pause,
  next). In it the tiles, six to a page and more behind the dots at the right (the wheel turns them too): Wi-Fi and Bluetooth
  (a click switches them, the arrow opens their page; the Wi-Fi tile is named after the network joined), Airplane mode (every
  radio, as the airplane key does), Accessibility (Settings > Accessibility), Power saver (power-profiles-daemon's power
  saver), Calm mode, Night light and Dark mode; then the brightness (a laptop's own screen) and the volume (its speaker mutes, its arrow
  opens the Sound output page), and at its foot the battery's level and a gear for Settings. Anything this computer does not
  have is left out, never greyed out: no Wi-Fi or Bluetooth adapter, no radio switch, no power profiles, no backlight, no sound
  server, no battery. **Wi-Fi page**: the switch, the networks in reach (strength, a lock on a secured one, the one joined
  first); a click joins a network joined before at once and opens Settings to join any other (its password, its sign-in page);
  More Wi-Fi settings and a fresh look for networks. **Bluetooth page**: the switch, the paired devices (a click connects or
  disconnects one), Add a new device and More Bluetooth settings. **Sound output page**: the outputs (a click makes one the one in
  use), the volume mixer (each app that plays, with its own volume) and More volume settings. Each page has a back arrow;
  Escape closes it. It reads Fylgja's Controls (the same readings, every second while it is open; what plays the players tell by
  themselves) and the brightness, the radios, the power profile, and the networks or the devices while their page shows; nothing
  is read while it is closed. The status button's sound icon follows the volume as the volume pop-up hears it change, without
  looking.
- **Calm mode** (YGG-699; quick settings, Fylgja's Controls and Settings > Accessibility): decorations that move stand still. It
  has no list of its own: whatever slides, grows, fades or plays asks `PanelConf::still`, which is Reduce motion or calm mode, so
  anything new that moves follows both. `calm` in panel.conf is `off`, `on` (by hand) or `saver`: the panel (`calm.rs`) hears on
  the system bus when the power saver comes into use and turns it on, and off again with the saver; a switch turned by hand
  stays until the saver's next change, and Reduce motion is never touched. `calm_with_saver = no` keeps the two apart. Nothing is
  asked again and again, and a daemon that does not run is not started.
- **The notification centre** (`packages/panel/src/centre.rs`): the date and time button opens it beside the taskbar as quick
  settings opens (above a bottom taskbar, beside a side one, below a top one); so do Super+N (as Win+N) and the panel's
  `ToggleCalendar` on D-Bus. A second click, Escape or a click elsewhere closes it. Two cards, in Windows 11's arrangement:
  - **Notifications**: the title, with Do not disturb (the moon) and Clear all on its right; Clear all only while there is
    something to clear. While Do not disturb is on, a note says so (with the time a Focus ends), or that the quiet hours are on
    and until when, with a link to Settings > Appearance > Notifications. Then the notifications grouped by app, the app with
    the newest first: each group shows its newest, and "4 more notifications" opens it out ("Show fewer" folds it again). A click
    on a notification opens it as a click on its pop-up does; pointed at, an x puts it away, and the x beside the app's name
    clears all of that app's. One that is longer than its row has a caret, which opens the row out to the whole text. A question
    that waits for an answer shows its buttons, and always has room: where the screen is small or the text large the month below
    makes way for it, then the whole calendar card. The wheel or a finger scrolls a long list. They are the same notifications as Fylgja's
    list and the right-hand pane (`notify.rs`): what is cleared, Do not disturb and an opened group are theirs too, and the centre
    open marks them read (the bell's count goes).
  - **With the keyboard**, which it has while it is open: Tab goes through everything that can be pressed, from the first notification (or
    the first question) down to Focus and round to Clear all, and Shift+Tab the other way; Up and Down go a line at a time, Left and
    Right stay in the line; Enter or Space presses. What the keyboard is on has a ring. In the list it stops on each notification,
    on its caret and buttons ([NOTIFICATIONS.md](NOTIFICATIONS.md)), and on "4 more notifications" or "Show fewer". Delete puts the notification away,
    on "4 more notifications" all of that app's; a question is answered, not put away. A click takes the ring away. Code: `centre::step`, `Store::key`.
    Test: `the_notification_centre_is_gone_through_with_the_keyboard` (packages/compositor/tests/apps.rs).
  - **Calendar**: today's date (a click goes back to this month) with a caret that folds the month away and back, and the
    month with arrows to the one before and after (the wheel over it turns it too). At its foot **Focus**: minus, the minutes
    (5 to 240, 30 at first), plus and a Focus button. Focus is Do not disturb for that many minutes: it is on at once, the foot
    counts the minutes left and offers End focus, and when the time is up Do not disturb goes off by itself, also with the
    centre closed. The end is kept in panel.conf (`notify_dnd_until`, beside `notify_dnd`; 0 when Do not disturb was turned
    on by hand), so a Focus outlasts a restart of the panel, and one whose time ran out while the panel was not running ends
    when it starts. Do not disturb switched by hand (here, in Fylgja's list or in Settings) ends a running Focus; turned on by
    hand it stays on until it is turned off. The month folded away and the minutes chosen are kept in panel.conf too (`centre_month`,
    `focus_minutes`). In the macOS-style layout Focus is at the foot of the list ([NOTIFICATIONS.md](NOTIFICATIONS.md)).
  - Light: nothing in it is timed while it is closed. The panel already wakes once a minute for the clock; Focus has no timer
    of its own: that wake-up is set for whichever comes first, the next minute or Focus's end, and while the centre is open,
    the next minute of its countdown (no seconds are shown, so nothing ticks every second).
- **Screen readers**: the taskbar is a tool bar, "Taskbar", with the buttons the bar and the dock have (the start menu, each app
  and its state, the add-ons, the arrow and how many are behind it, the tray, the clock); an open menu (the taskbar's, an app's, a
  tray icon's, the arrow's list) is a menu of its entries, the edges radio buttons with the current one checked and "Lock the taskbar" a check box with its state, each a reader
  can choose. The date and time button reads the time, the date and the unread count (and "Do not disturb on"); the
  notification centre is a dialog, "Notification center", whose buttons all have names: each notification by its app and title,
  its caret ("Full text, hidden"), a question's buttons by their labels, a group's "N more notifications" or "show fewer", Do not
  disturb with its state,
  Notification settings, the month's arrows, the minutes, "Focus for 30 minutes" and "End focus, 24 min left". Quick settings is a dialog, "Quick settings": each tile named
  with its state ("Wi-Fi, on, connected to" the network, "Bluetooth, off", "Night light, on"), each arrow where it leads ("Wi-Fi
  networks", "Sound output"), the dots "Tiles, page 1 of 2, shown", the media buttons with what plays, and the brightness and
  the volumes as sliders with their level ("Volume, 64%"), which a reader sets (AT-SPI's value) or steps by 5 %, never by a
  click; on a page behind, "Back", the switch, each network ("Library Guest, open, signal 64%", "saved"), each device
  ("connected" or "paired"), each output and the links to Settings.

![The taskbar's menu](../assets/screenshots/taskbar-menu.png)

![The taskbar on the left with the start menu](../assets/screenshots/taskbar-left-start.png)

![Quick settings](../assets/screenshots/quick-settings.png)

![Quick settings' Wi-Fi page](../assets/screenshots/quick-settings-wifi.png)

![The notification centre over a bottom taskbar, Do not disturb on](../assets/screenshots/notification-centre.png)

![The notification centre beside a left taskbar, a Focus running](../assets/screenshots/notification-centre-left-focus.png)

![Settings > Appearance > Taskbar, with the taskbar at the bottom](../assets/screenshots/settings-appearance-taskbar-windows.png)

The pictures' notifications, Wi-Fi, Bluetooth, sound, what plays, and Fylgja's Top apps are made up (`tests/screenshots/panel-fixture.json`, read by a debug build
of the panel named in `YGGDRASIL_PANEL_FIXTURE`; a release build never reads it).

Tested: `packages/panel/src/taskbar.rs` (the edge a drag points at, where the cards go on each edge, where the apps go, what gives
way at the far end, the menu locked and unlocked), `a11y.rs` (the taskbar and its menu, the notification centre and quick settings
with its sliders' steps, for a reader), Settings (`layout_tests`: the Dock and Top bar or the Taskbar page by the layout, the alignment's words by the
edge, the clicks and what they write; `appearance:taskbar`), the installer (the Layout in the plan) and
yggdrasil-install-system (the account's panel.conf written for Windows-style, none for macOS-style, an unknown layout refused),
the compositor's table (Win+A), `tests/a11y/panel_a11y.sh` (quick settings over AT-SPI, its Wi-Fi page opened by a reader) and
`tests/a11y/settings_a11y.sh` (Windows-style chosen and the Taskbar page opened by a reader), `centre.rs` (the groups
folded and opened out, a long text opened out in its row, the list's scrolling, also through a row higher than the list, the
room for a question on small screens, Focus's minutes and countdown, the note,
the cards' heights, what can be clicked, the centre beside the taskbar on each edge, auto-hidden or not), yggdrasil-conf
(Focus started, ended by time and by hand, kept in panel.conf), `quick.rs` (the networks, devices, radios and power profile read, the tiles
and sliders only for what there is, the pages' heights), and on the headless compositor
`quick_settings_opens_beside_the_taskbar_with_its_pages` (the status button, the Wi-Fi page and back, Escape, its readings
only while open), `the_notification_centre_opens_beside_the_taskbar_and_focus_ends_by_itself` (the date and time button, the
centre above the taskbar, Focus started from it and written to panel.conf, Escape, Focus's end reached with the centre closed and
Do not disturb off again, the panel's wake-ups open and closed) and `the_windows_layout_has_one_taskbar_that_moves_to_any_edge` in `packages/compositor/tests/apps.rs`: no bar and no dock, the
taskbar at the bottom and the room it reserves, a drag to the left with its preview, the menu's Top, the lock from the menu and
a drag that then does nothing, an app's window list, a full-screen window, auto-hide, and the layouts switched both ways. The
leak test (`packages/panel/tests/leak-stress.sh`, `LEAK_LAYOUT=windows`: the taskbar's menu, quick settings, the notification centre with
the round's notification in it and the taskbar moved to every edge each round) and the churn test (`packages/compositor/tests/churn.rs`, `YGGDRASIL_CHURN_LAYOUT=windows`: the taskbar's app
buttons clicked and rested on) run in CI in both layouts. Measured on my PC (debug builds, 20 rounds each): the leak test keeps 6 mappings and 2280 kB
Windows-style (9 and 2304 kB macOS-style); the churn test grows the compositor by 1.1 MB and the panel by 0.25 MB (allowed 6
and 3 MB). Idle, headless over 60 s, the panel's main thread wakes 3 times in either layout (the clock's minute), with the
notification centre closed or open and with or without a Focus running (6 with the centre open and a Focus counting down);
quick settings open reads every second, as Fylgja's open card does.

Known limitations: Quick settings has no spatial sound and no
brightness for external monitors (DDC), and its Wi-Fi page lists seven networks at most. Fylgja, opened by its keys, hangs from
the screen's top edge without its section titles (the top bar draws them). The notification centre counts Focus down in
whole minutes.


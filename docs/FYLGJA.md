# Fylgja (the notch)

Named for the Norse spirit that follows a person for life. A tribute to hitodama: a black tab in the
top bar's middle that opens into a card. Hover to open, wheel to move between sections, move the
pointer away to close; or open it by a shortcut and use it with the keyboard alone (below). Code:
`packages/panel/src/fylgja.rs`.

![Fylgja, Stats: processor, graphics card, memory, disk, network, the busiest apps](../assets/screenshots/fylgja-stats.png)

![Fylgja: the notification history](../assets/screenshots/fylgja-notifications.png)

## How it behaves

- Rest the pointer on the closed tab for about a moment and, if something is playing, a small card
  slides down with it (cover, title, artist, previous / play-pause / next; "What is playing" below). With nothing playing the
  tab just stays as it is; the wheel or a click on the tab still opens the full notch.
- The wheel (or a click on the card) opens the full notch. All six section titles are always shown in
  the black band along the top, the current one lit; scroll to move on, or click a title to go there. Moving the pointer away slides it back up.
- Opened by a shortcut it stays until Esc or a click outside, and it takes the keyboard: **Super+N** on Notifications, any
  section by a binding of my own (`fylgja N` in `shortcuts.conf`, N from 0 Controls to 5 Power; `yggdrasil-panelctl fylgja N`
  does the same). **Super+S**, a question for Sarina, grows a pill with a voice wave out of the notch instead (see Labyrinth's
  [SARINA_VOICE.md](https://github.com/Artifex-Technologies/Labyrinth_OS/blob/main/docs/SARINA_VOICE.md)); the clipboard
  history (**Super+V**) is a window of its own now (below).
- While open, the bar's black tab widens into the card so there is no separate bar or step.

## The keyboard

The notch can be used (YGG-215) without the mouse. It has the keyboard when a shortcut opened it (or after a
click on the card, when the pointer opened it); then:

| Keys | What it does |
| --- | --- |
| ← / → | Move between the section titles; past the last it goes round to the first, and back |
| Tab / Shift+Tab | The same, on / back |
| Home / End | The first title (Controls) / the last (Power) |
| Enter or Space | Open the section whose title has the focus |
| Esc | Close the drop-down over the card (Controls' list of sound outputs or Night Light's settings), else the notch |

The focus is a ring in the accent round the title, as the start menu rings its focused button. It shows only once a key was
used: a click or the wheel hides it, and the next key brings it back from the open section. Moving the focus opens nothing;
only Enter or Space does, as a click on the title does. The titles are one row, so ↑ and ↓ do nothing; what is inside a section
(the tiles, sliders and buttons) is still reached with the mouse only, but for the carets of long texts and the buttons of a
question in Notifications ([NOTIFICATIONS.md](NOTIFICATIONS.md)) and the button in Stats: ↓ goes to it, ↑ or Tab back to the
title, Enter or Space presses it. In Today a letter goes straight into the reminders' field ("Reminders"). A screen reader follows the focus: the titles are the
bar's buttons "Fylgja, Controls" to "Fylgja, Power" (`packages/panel/src/a11y.rs`), and the one with the ring has the reader's
focus. What is in the open section is told too, with its values and by name, and a reader's click presses it
([ACCESSIBILITY.md](ACCESSIBILITY.md), "Known limitations", item 1). Nothing runs or redraws while no key is pressed.

Proof: the unit test `the_arrows_move_between_sections_and_enter_opens_one` (packages/panel, `fylgja::key_act`: moving, wrapping,
opening, Escape); `the_notch_is_used_with_the_keyboard_alone` in packages/compositor/tests/apps.rs, the panel on the headless
compositor (opened on Today by its shortcut it has the keyboard; Right rings Stats and then Notifications without opening them,
Enter opens Notifications, a click hides the ring, Right and Space open Wallpaper, Home then Left goes round to Power, Esc
closes it and gives the keyboard back, each seen in screenshots); and tests/a11y/panel_a11y.sh (Right puts a screen reader's
focus on "Fylgja, Stats"; closed, the panel holds no focus).

## Sections

Controls, Today, Stats, Notifications, Wallpaper, Power (in that order). The clipboard history, once a section here, is a window
of its own: `yggdrasil-clipboard` (Super+V), see [packages/clipboard/README.md](../packages/clipboard/README.md).

| Section | State |
| --- | --- |
| Controls | Built: tiles for Wi-Fi (tap = radio on/off, chevron = Settings), Bluetooth (same), Audio (tap = mute, chevron = a drop-down list of outputs over the card, shown only when there is an output), Night Light (tap = on/off, chevron = a drop-down under the tile with the temperature, 1,500-5,500 K, on a slider painted in the colours it gives, and a Night Light settings button that opens Settings > Displays, where the schedule and the gradual fade are; the icon is the one omarchy-nightlight shows, Material Design Icons' theme-light-dark; see below) and Dark mode; the master volume bar (click a point or drag to set the level; the app sliders drag too) with a caret, shown only while an app is playing sound, that drops down a mixer (every app playing sound, each with its own slider); and a now-playing card (left out, so the card gets shorter, when nothing is playing) with the cover (the browser's video thumbnail when the browser gives one), title, artist, buttons and progress |
| Today | Built: time with seconds, full date, number of open windows, and reminders (see "Reminders") |
| Stats | Built: ring gauges for CPU (name, clock, process count), GPU (name, load, clock, VRAM used / total) and RAM (used / total, free); under them the disk (name, used / total), network speed now (down, up) and uptime; on the right the top apps by CPU or RAM (a switch), and an internet speed test; along the bottom a button that opens Task Manager and closes Fylgja (only when Task Manager is installed; by the mouse, with Down and Enter, or by a screen reader). Read once a second only while Stats is showing. The speed test runs only when its button is pressed: it downloads about 40 MB and uploads about 15 MB against Cloudflare's speed servers (`speed.cloudflare.com`) with `curl` |
| Notifications | Built: grouped by app, newest group first; open a group to list them, click one to go to the app, a caret opens a long text out to all of it and a question that waits has its buttons (Allow / Deny), by the mouse or with Down, the arrows and Enter, Clear all (see NOTIFICATIONS.md). Replaced the old Apps section |
| Wallpaper | Built: thumbnails of the pictures on offer (the built-in ones and folders of my own), the one in use marked, click to apply (the panel draws the wallpaper itself and keeps the chosen picture's path in `~/.config/yggdrasil/wallpaper`; no KDE tool), pages; folders of my own added and removed; a slideshow (see below) |
| Power | Built: Lock, Sleep, Hibernate (when the machine can), Restart, Shut down |

## Reminders

Today has a field for quick reminders (YGG-694, `packages/panel/src/reminders.rs`). A line such as "call mom 6pm" or "tomorrow 15:00
dentist" is understood while it is typed, and what was understood stands under the field ("Tomorrow, 15:00: dentist") before Enter
or Add keeps it. A line without a time, or with one that has passed, is not kept; the words under the field say what is missing.

- **Times**: `6pm`, `6:30 pm`, `18:00`, `at 6`, `noon`, `midnight`, `tonight`, `tomorrow evening`, `in the morning`, `in 20 minutes`,
  `in half an hour`, `in 2 days`. A time without a day is the next one the clock shows; "at 6" beside a day is the afternoon's from
  1 to 6 and the morning's from 7 on; a day without a time is 9:00. With a 24-hour clock "6:30" is the morning's.
- **Days**: `today`, `tomorrow`, `Friday`, `next Friday` (never today), `January 5`, `5 Jan 2027`, `on the 5th`, `2027-01-05`, `next
  week`, `next month`. The first day and the first time in the line count, the rest is the text. The words are English.
- **The list** under the field shows five at a time, the next one first. A click on one puts it into the field to be changed, its x
  removes it. With the keyboard: a letter or Down goes to the field, Down on to the list, Enter changes one, Delete removes it,
  Escape empties the field, then leaves it.
- **At its time** a reminder is a notification with Done and In 10 minutes that stays until it is answered. With Do not disturb or
  over a full-screen window nothing pops up: it waits in the list of notifications, with its buttons. Muting "Reminders" in
  Settings > Notifications works as for an app. One whose time passed while the computer slept or was off is told of once, right
  after, with the time that it was for.
- They are in `~/.local/state/yggdrasil/reminders.json`, readable by this account only, and go nowhere else. Nothing looks at them in
  between: the clock's timer in the panel is set to the first of them. A reminder is a moment, not a time on the wall: in another
  time zone it comes at the same moment.

Proof: the tests in `reminders.rs` (about 60 lines and what they mean, keeping, changing, removing, a file that is broken or cannot be
written) and `a_reminder_is_told_of_once_and_typed_in_the_notch` in packages/compositor/tests/apps.rs.

## What is playing

The small card, Controls and the Windows-style layout's quick settings show the song of one player (a music player, a browser, a
video player: whatever says on the session bus what it plays, MPRIS), and the media keys move that same player (YGG-587).

- **The panel knows it without looking.** One thread (`packages/panel/src/media.rs`) hears what the players tell by themselves:
  one that comes or goes, the next song, a pause, a jump. So the small card opens at once, also for a player that was there
  before the panel. No program is started for it, and nobody is asked again and again: how far the song is, is counted on from
  the last place its player told, and the players are asked once when the notch or quick settings opens. While a song plays and
  nobody looks, nothing wakes.
- **Which player counts**, when there are several (`packages/panel/src/players.rs`): one that plays before one that is paused; of
  several that play the one that began last; when none plays the one that played last. What was before the panel came, nobody
  knows: then it is the one that came to the bus last. playerctld only repeats another player and does not count. The keys'
  program (`yggdrasil-mediakey`) asks the panel for the player (`MediaPlayer` of `org.yggdrasil.Panel`), so a key moves the one
  that is shown, on the lock screen too. When the panel does not answer within half a second, it goes by the same rule itself.
- **A player is not trusted**, since any program can say that it is one. One that never answers, talks nonsense or floods the bus
  holds up nobody else; one that says far too much is not listened to for two seconds at a time. A title is shown on one line,
  without control characters, and cut after 300.
- **Covers** (`packages/panel/src/covers.rs`) are looked for only while the notch or quick settings is open, on a thread of their
  own. A file counts only when it is a plain one, never a pipe or a device, of at most 32 MB. From the web only https counts, also
  when the picture has moved, with 5 MB and six seconds at most. PNG, JPEG and WebP are shown up to 4096 by 4096 pixels, a GIF
  up to about 3500 by 3500, or as many pixels in another shape: the size a picture says it has is looked at before it is unpacked.
  The 16 covers from the web that were shown last are kept in `~/.cache/yggdrasil/fylgja/`, so that each is fetched once.

Proof: `packages/panel/tests/media.rs`, with stand-in players on a bus of its own (one that was there before the panel, the next
song, a pause, a jump, one that goes, two in every order for the panel and the keys, a crowd of seventy, one that never answers,
one that floods the bus, nonsense, very long titles); `covers.rs` (a pipe, a file that is too large, http, a picture that moved,
broken ones, ones that would fill the memory, what is kept); and on the headless compositor
`a_player_from_before_the_panel_is_in_the_notch` in packages/compositor/tests/apps.rs: the small card with its cover, the key and
the card's button on the player that is shown, no program started, no wake-ups while a song plays and nobody looks, and a cover
on the web asked for only once somebody does.

## Night Light

Yggdrasil's own code (YGG-219), shared by the notch and
Settings > Displays (the same settings, shown as rows there): `packages/yggdrasil-conf/src/nightlight.rs`. What the screen shows
is worked out from the settings and the clock; the tint is a colour matrix (the light's colour at that temperature, red, green
and blue each scaled by its share) that the compositor puts into every screen's gamma table, set through its control socket
(`ctm set`, through yggdrasil-wm; `packages/compositor/src/ctm.rs`), and screens plugged in later get it too. One thread in the
panel (and one in Settings while it is open) sends it when it changes and wakes at most once a minute; nothing else is started.
The settings are kept in `~/.config/yggdrasil/nightlight.conf` (`key = value` lines); the old `~/.config/hypr/hyprsunset.conf`'s
first line is read once when that file is not there yet.

- Without a schedule the switch turns the light on and off and it stays that way, also after signing in.
- With a schedule the light is on from the turn-on time to the turn-off time. With the fade it eases in from the turn-on time
  and out from the turn-off time over its minutes, a step a minute, evenly in mireds (the idea from omarchy-nightlight). The
  switch overrides the schedule until it would next change the light: on until the end of the next fade out, off until the
  next turn-on (`~/.local/state/yggdrasil/nightlight-override`).
- A new temperature or schedule shows at once.

## Wallpaper

The section (YGG-214) says which picture is in use, takes folders of my own, and has a slideshow. Settings >
Appearance > Wallpaper has the same choices; both write `~/.config/yggdrasil/wallpapers.conf` (`key = value` lines,
`packages/yggdrasil-conf/src/wallpapers.rs`), and the panel takes up a change from either as it is written. How it makes the
picture for the screens, beside everything else: [PANEL.md](PANEL.md), "The wallpaper".

- **The one in use.** Its thumbnail has an outline in the accent just outside it and a tick in its top right corner (the mark
  Settings puts on it too); the others get a thin light outline only under the pointer. The section opens on the page with the
  picture in use. A screen reader finds the pictures of the page shown as a list, "Fylgja, Wallpaper", each by its title, or its
  file name when it has none, the one in use as "NAME, current"; a reader's click on one makes it the wallpaper
  (`packages/panel/src/a11y.rs`).
- **What a picture says of itself.** A text file beside it can give it a title and name the column that stays in the middle when it
  is cut ([CONTRACTS.md](CONTRACTS.md), "A wallpaper's text file"): the thumbnail then shows the picture around it, as the
  screen does.
- **Folders.** The **Folders** button under the thumbnails drops down the list: **Built-in pictures** (the folders the system
  offers: `/usr/share/wallpapers`, Yggdrasil's own, the branding's default's), each folder of mine with a × to remove it, and
  **Add a folder…**, which asks the desktop's file chooser (the FileChooser portal: in Yggdrasil it is Minos) for a folder and
  closes the notch while it is open. A folder of mine is kept (`folder = PATH`) until it is removed; while it is not there (a
  drive not plugged in) its pictures are passed over and the list says "(not found)", and they come back with it. Its pictures
  come after the built-in ones, each folder sorted by name; png, jpg, jpeg and webp, in any case of letters. The folders are read
  on threads (`packages/panel/src/offered.rs`), one for each folder of mine: a network drive that does not answer holds up
  neither the bar nor the other folders, and its pictures from the last time stay on offer until it has answered.
- **Slideshow.** The switch under the thumbnails turns it on; then a button beside it drops down the time: every 5, 15 or 30
  minutes, every hour, or once a day (`slideshow = on`, `every = MINUTES`), and the Folders list gets a box before each folder:
  whether the slideshow takes its pictures (`skip = PATH`, `skip_built_in = yes` for the ones left out). The next picture is
  drawn at random from those this round has not shown, so none comes twice before all were shown. Turned on, or given another
  time, it counts from then; a picture chosen by hand starts the count again. A change waits up to ten seconds for folders that do
  not answer, then goes on without them.
- **Light.** The thumbnails are made in the background for the page shown and the next only (at most 48 kept), so a folder of
  hundreds of pictures costs no more than the pages looked at. One picture at a time is unpacked, the wallpaper's included, and
  one that would take more than 1 GB for it is not shown (`packages/panel/src/unpack.rs`). The slideshow is one timer in the panel
  (`packages/panel/src/slideshow.rs`): a wall-clock timerfd armed for the moment the next picture is due, so a change that came
  due while the computer slept comes as it wakes, and one that came due while the panel was not running comes as it starts.
  With the slideshow off there is no timer and nothing runs; it also runs only while the panel draws the wallpaper. While a
  game runs (game time: the same look through /proc as `yggdrasil-gametime`'s, [GAME_TIME.md](GAME_TIME.md)) the change
  waits, five minutes at a time, until the game is over. Where it is (the time of the last change, what this round has shown)
  is kept in `~/.local/state/yggdrasil/wallpaper-slideshow`.

Proof: in packages/panel, `the_current_wallpaper_is_marked` (the accent outline and the tick round the picture in use only, drawn
by the notch's own code; the page it opens on), `my_folders_are_listed_kept_and_removed` (a folder added, kept in the file,
passed over while it is not there, removed; the drop-downs' rows and the boxes with the slideshow on),
`a_reader_hears_which_wallpaper_is_current`, `a_folder_that_never_answers_holds_up_nothing` (`offered.rs`, with a made-up drive), and in `slideshow.rs` the order (`no_picture_comes_twice_before_all_were_shown`,
`the_next_picture_is_picked_from_those_left`) and the timing against a made-up clock
(`a_picture_changes_at_the_time_chosen_and_waits_during_a_game`, `the_timer_fires_once_at_its_time`); in
packages/yggdrasil-conf, the file and the pictures listed (`wallpapers.rs`). On the headless compositor
(packages/compositor/tests/apps.rs), `the_notch_marks_the_wallpaper_in_use_and_the_slideshow_changes_it`: my folder's
pictures on the page the notch opens on, the accent outline round the one in use only, no change while a stand-in game runs,
then the picture that was due put up as the panel starts and shown as the wallpaper, and the panel still (at most 6 wake-ups
in 3 s) with the slideshow on; `the_panel_ticks_only_while_something_goes_on` still passes with it off. tests/a11y/panel_a11y.sh
reads "The Castle, current", the title of a picture named b-test.png, over AT-SPI.

## Known limitations

- Not tried on a real session or real hardware: adding a wallpaper folder through the file chooser (the tests write the
  folder into wallpapers.conf), the slideshow across a suspend and its wait during a game, Orca reading the keyboard focus
  (the test reads it from an accessibility bus of its own), the Wi-Fi and Bluetooth toggles with a real adapter, Night Light on
  a real screen (the schedule, the fades, the hand switch and the file are tested, and the compositor's tint through its
  control socket headless), choosing another sound output, the media buttons and keys, the volume sliders and the per-app volume
  rows against a real player, Super+V and Super+S on a real keyboard (`packages/compositor/src/shortcuts.rs` binds them), and
  Hibernate.
- The progress bar is display only: clicking it does not seek.
- Stats: the NVIDIA readings come from `nvidia-smi` (only the parsing is tested, against a sample line); AMD is read from
  `/sys` and untested; Intel graphics are not read.
- The speed test is approximate (a few streams of a few MB); a gigabit line reads low.
- A cover on a server that has only plain http, as some music servers at home do, is not shown.
- The player says where its cover is. A program that pretends to be one can so have the panel ask any https server for a picture,
  also when it may not go online itself. That server learns that the notch was opened, and my internet address.
- Once the card sat 28 px too high after clicking a dot; it has not happened again.

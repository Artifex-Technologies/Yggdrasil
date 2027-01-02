# Accessibility

**The installer** speaks on every page: the step it is on ("Step 3 of 10"), why Next is greyed out
(its description), each field by the label above it, the Wi-Fi rows, disks, partitions, font cards and time zones by name with
what is chosen checked or selected, and its drop-downs, search field and zoom buttons by name (docs/INSTALLER.md, "Screen
readers"). The time zone picker is shared, so Settings > Date & time has the same list, search and buttons, and its map is no
longer an unnamed Tab stop. Proof: `tests/a11y/installer_a11y.sh` (CI) reads every `--demo` page over AT-SPI and finds no
field, combo box, dialog or control without a name and no "unknown" node. Not heard with Orca on a real session yet.
It can be used with the keyboard alone: one ring around whatever has the keyboard, a sensible first control on each page, lists
as one stop with the arrow keys, and no Enter that erases or installs by itself (docs/INSTALLER.md, "With the keyboard alone").
Proof: `everything_the_keyboard_stops_at_shows_it` walks Tab through every page.

**The window buttons** (Minimize, Maximize, Close) come last for Tab and for a screen reader in every app that draws them with
`yggdrasil-ui`, after the window's own controls, and show a ring when they have the keyboard, in both layouts and on either side. Test:
`the_window_buttons_come_last_for_tab_and_show_the_keyboard`.

**What the egui apps draw by hand** has a name and a state for screen readers. The on/off
switch (`yggdrasil_ui::widgets::switch`) is a toggle button named after its row, pressed when on. In Settings a row that opens a
page is a button named by its title, its grey line the description (the › after it is skipped); a Wi-Fi network's or a
device's row is a button and its (i) a button of its own, "NAME details" (also a stop for Tab); a control in a row that has
no name of its own (a switch, a slider, a drop-down) is named after the row's title (`egui::Ui::name_inputs`); a segmented
choice, the accent colours and a controller's light-bar colours are radio buttons, the chosen one checked; accounts and apps
are buttons by name, icon buttons by their tooltip, and the About page's logo a picture. In Minos the files of the details list
and the gallery are the items of a list "Files", each named after the file (Chinese or Arabic names as they are), its kind and
size the description, selected or not; the tabs, the address bar's folders, the toolbar and the sidebar are named buttons.
The title bar's drag strip and Minos's empty list area take no keyboard focus, so they are no Tab stop and nothing
unnamed to a reader. Nothing of this is built while no screen reader listens (egui builds no tree then; yggdrasil-ui's
`without_a_reader_nothing_is_built`). Proof: `tests/a11y/settings_a11y.sh` (CI) reads Settings' General, Wi-Fi & network,
About and Accessibility pages and Minos's gallery over AT-SPI and finds no control without a name on them; a page's row is a
button by its title that a reader's click opens; High contrast is a toggle button "High contrast" that a reader's click turns
pressed; Minos's files are list items by name, kind and size, and a reader's click selects one. Not heard with Orca on a real
session yet.

**Settings' drawn pages** (YGG-239): each point of a fan curve is a slider of its own ("Point 2 of 5", "50% at 60 °C") that Tab
reaches; the arrow keys move it a degree or a percent, five with Shift, never past its neighbours. In the display arrangement
each display says where it stands ("left of Display 1"), and Shift with an arrow key puts it at that end of the others. The
edges between the columns of Minos's details list have names as well ("Right edge of Size"); only the mouse moves them.
Proof: the tests in `packages/settings/src/curve.rs`, `displays_ui.rs` and `packages/minos/src/views_tests.rs`.

**Small windows in an app** (YGG-835): Escape closes what Minos, Agora, Settings and Pictures open inside their own window, and
answers a question with Cancel ("File already exists" with Stop: the rest is not copied). Of two that are open it closes the one in
front, and a list that is open in it before that. A sign-in to Proton Drive that is under way and a cleaned copy that is being made
stay, and the key is for the window behind them. Tab goes through the answers as they are seen: first the one that changes nothing
(Cancel, Close), then the one that does something. Code: `packages/yggdrasil-ui/src/smallwin.rs`.

**Settings with the keyboard alone** (YGG-553): Tab goes through the pages at the side and everything on a page, with the
installer's ring, and what gets the keyboard is brought into sight, in small windows too; Page Up and Page Down move the page.
A page, a question or a form that is opened with the keyboard has it at its start, before its first control: Enter held down
answers no question that has just opened. Closed again, the keyboard is back where it was, after Back on the row that opened the
page. Alt+Left is Back anywhere but in a text box. In the window for a Wi-Fi password Tab goes on to Cancel and Connect. Two
pictures are for the mouse alone, as what is on them is reached another way: the storage analyzer's (its list has the same) and
the fan curve (its points are the stops). Code: `packages/settings/src/keys.rs`; test: `walk` in `src/sizes.rs` goes through
every page of each made-up system with Tab.

**Minos with the keyboard alone** (YGG-735): the files are one stop for Tab, in the details list as in the gallery. The ring is
around the file that the arrow keys are on, and a screen reader hears that file. Every other control Tab comes to has a ring as
well, and its keys: Enter on a column's heading sorts by it and opens no file. Proof: `packages/minos/src/stop_tests.rs`; what
decides it is in `stop.rs`. Not heard with Orca on a real session yet.

**The Task Manager** by a screen reader and the keyboard (YGG-239): its tabs, tiles (their numbers are the description), column
titles (with the way they sort) and tables have names; a line of a table is an entry of a list by its program's name, its numbers the description (so a change every second
is not read out again), chosen or not, a group opened out or not; in Details as a tree also how deep it stands. A table is one stop for Tab with a ring round the line; the
arrow keys, Page Up and Down, Home and End go through it, Right and Left open a group out and close it, and the Menu key or
Shift + F10 opens the line's menu ([keys/taskmanager.md](keys/taskmanager.md)). The graphs are not read
out: their numbers stand beside them as text, and each logical processor's says its own. Proof: `packages/taskmanager/src/reader_tests.rs`. Not heard with Orca on a real session yet.

**The Event Viewer** has the same table (`packages/yggdrasil-ui/src/table.rs`) for a log's entries and for the page Problems: an
entry is read out as "Error, kernel: " and its message, with its time as the description. The arrow keys choose one from anywhere
in the window and bring the keyboard there, and going back from a problem's entries gives it to that problem again. Proof:
`packages/events/src/reader_tests.rs`.

**The small apps** by a screen reader and the keyboard (YGG-239): the password box, Clipboard, Authenticator, Calculator,
the video player, Sudoku, 2048 and the question before a screen is shared (YGG-740). Every button that shows a sign says
what it does ("Mute (M)", "Square root"), Tab reaches it and a ring shows where the keyboard is. In Clipboard and
Authenticator the search line keeps the keyboard and a reader is told of the entry that ↑ and ↓ choose. Sudoku's board is
one stop for Tab that says the chosen cell ("Row 1, column 2: notes 3 7"), 2048's board is read out row by row, the player's
position and volume are sliders. Space and Enter on a button press that button and do nothing else. What is typed into the
password box is never in what a reader gets. Proof: `reader_tests` in each app, over the window in
`packages/yggdrasil-ui/src/testing.rs`. Not heard with Orca on a real session yet.

**The egui apps** (Settings, Minos, Agora, the installer, the Task Manager, Notes, the password box, Calculator and the
rest) speak to screen readers. Every egui app is on eframe/egui 0.38, whose `accesskit_unix` 0.24 watches at-spi2-core's
`IsEnabled` (below), as the panel and the lock screen do. With it each window is named after its
title and the window buttons (Minimize, Maximize or Restore, Close) are buttons by name (`yggdrasil-ui`); in Settings the
sidebar's pages are toggle buttons by name and the search field has its name. Proof:
`tests/a11y/settings_a11y.sh` (CI, the `compositor-headless` job) runs Settings on the headless compositor with an
accessibility bus of its own, switched on before Settings starts as when Orca already runs; the registry lists it with its
window "Settings", the search field, the sidebar's pages, the General page's title and rows and the Close button, and a reader's
click on Wi-Fi & network opens that page. An idle egui app stays idle: Calculator idle on the headless compositor with an
accessibility bus, voluntary context switches of all its threads over a minute: 0 with no screen reader, 4 with one switched on
(at-spi2-registryd pings every application it lists every 30 seconds). Not heard with Orca on a real session yet.

**Color filters** in Settings > Accessibility, done by Yggdrasil's compositor:
greyscale, and red-green (protanopia), green-red (deuteranopia) and blue-yellow (tritanopia), the Daltonize corrections,
each one colour matrix (`packages/compositor/src/filter.rs`). Settings
writes panel.conf's `color_filter`; the compositor reads it as the file is written, so a choice is in force at once and again
at the next sign-in, on every screen and on one plugged in later. Where a screen's graphics card has a colour matrix of its own
(the CTM), the filter goes there with Night light's tint as one matrix and costs nothing to draw; elsewhere the compositor
draws the screen through a shader. With software drawing (Safe Mode) there is no filter, and the page says so. Proof: the
matrices checked against Daltonize's steps, and a filtered pixel read on two screens headless (`tests/outputs.rs`,
`a_colour_filter_draws_every_screen_through_its_matrix_at_once`); not seen on a real screen yet.

**Text size, high contrast and reduce motion** (Settings > Accessibility) reach the panel and the lock screen, not only the
egui apps. The bar, the start menu (both themes), Fylgja, the calendar and the Notification Center,
notification pop-ups, tray and dock menus, the window lists, add-on cards, the volume pill, the log-out card, the shortcuts card
and the voice island are drawn as many times bigger as the text size says, up to 1.75 times (`paint::ZOOM_MAX`: past it the
bar's pills no longer fit beside the notch on a small screen; the egui apps go on to 2.5): text, pills, icons and the room
around them, and the bar's height with them (28 pixels at 100 %, 42 at 150 %, and windows keep clear of it). The dock keeps its
own icon size (Settings > Dock) and has no text; the name beside an icon, its menus and window lists grow. High contrast makes them black and white
whatever the style and the bar's and dock's opacity: opaque black pills and cards, white text, dim text and lines light enough
for the levels of the egui apps' high contrast (text and dim text 7:1, lines 3:1, status colours 4.5:1; one check for all of
them, `yggdrasil_conf::contrast`), the accent brightened until it reads at 7:1 on black with black or white on it, tiles and
buttons outlined. Reduce motion: Fylgja is open or gone at once (no slide, also when a finger lets go of it), and the voice
island appears and goes without growing. Calm mode (the switch below it, and in quick settings) does the same without touching
Reduce motion, and comes on with the power saver ([PANEL.md](PANEL.md)). The panel takes up a change as panel.conf is written (its inotify watch; nothing
polls): high contrast and reduce motion at the next frame, a new text size by asking the compositor for the new sizes (an open
menu closes). The lock screen draws with the signed-in account's own text size and high contrast (LOCKSCREEN.md). Proof: in
packages/panel, `the_bars_text_is_drawn_bigger_with_the_text_size` (the bar drawn at 150 %: the clock's lettering 1.5 times as
wide and tall, about 2.25 times the ink), `high_contrast_meets_the_contrast_levels` (every pair of the bar, dock, start menu and
cards, six accents, and the clock's pill drawn opaque black on a see-through bar) and
`with_reduce_motion_a_slide_is_over_at_once`; on the headless compositor (packages/compositor/tests/apps.rs)
`the_bar_follows_the_text_size_and_high_contrast` (42 pixels and a black pill, back to 28 as the file is written) and
`the_lock_screen_follows_the_accounts_high_contrast`; the panel's idle test passes with them.

**Colours in our apps** (without high contrast): in every colour scheme, light and dark, dim text and words in red and amber have
at least 4.5:1 on each ground they stand on, and green marks and the installer's bar of steps 3:1. The red of a button that
deletes is a darker one than the red of words in the usual dark colours, so that white reads on it. Proof:
`words_and_marks_read_in_every_palette` (packages/yggdrasil-ui) and `what_is_written_reads_in_every_scheme`
(packages/yggdrasil-conf).

**Tick boxes and rings** (one of several choices, `theme::radio`) have a line of at least 3:1 where the style gives them none, in
menus too, so one that is not chosen is seen and not only its words further in. With high contrast their inside is as light or dark as
a text field's, so the tick reads. Proof: `an_empty_tick_box_is_seen_in_a_menu_and_outside_of_it` and
`a_choice_and_a_slider_are_seen_in_a_menu` (packages/yggdrasil-ui). In the menus of apps' tray icons the panel draws a ring, with a dot
in it when it is chosen: `an_entry_that_is_not_chosen_has_a_ring` (packages/panel).

**Text over the wallpaper** (without high contrast): the bar, the dock and the taskbar let some of the picture through (31 % as they
come). The thread that makes the wallpaper for a screen also notes how dark and how bright it is along each edge, in eight strips
(packages/panel/src/under.rs, 3.4 ms at 3440 x 1440), and `shell::look` gives text and dim text 4.5:1 on the darkest and on the
brightest of what lies under them. First the text gets lighter or darker; when its own side does not get there it is the other
style's; the shelf lets less through only over a picture that no one text reads on. A shelf set to 0 % stays off. One that hides by
itself slides in over windows, so it counts on anything. Every other text of the panel's cards has 4.5:1 too, in every accent and
scheme: an accent on which neither white nor near-black gets there (Red) is drawn a touch darker. Proof:
`the_text_on_a_shelf_reads_over_every_wallpaper` (every opacity, scheme and style over seven grounds) and
`every_text_on_every_card_can_be_read_in_every_accent`.

**Settings at a large text size:** its window opens as many times larger as the text, as far as the screen has room, and every
page works in what is left: on a 1366 x 768 laptop that is 675 x 313 points at 200 % and 540 x 251 at 250 %, and 273 x 257 for a
window put to one side of that screen. The fonts made for reading (below) are tried too, OpenDyslexic with letters 1.7 times as
wide (not in half a screen). Every control has a name that says what it is for, sliders and text boxes too. A narrow window has
the list of pages behind the button "Pages and search" at the top left, for the keyboard and screen readers too (the button says
whether the list is open, the search box has the keyboard as it opens, and Esc gives it back to the button). What asks something
over a page is never higher than the window and scrolls, so its buttons can always be reached. How, and the test that lays out
every page: [APPS_SETTINGS.md](APPS_SETTINGS.md#the-layout).

**Agora at a large text size** (YGG-839): its window opens larger with the text too, and where that leaves fewer than 760 points
its pages stand as tabs in the top strip: [MARKETPLACE.md](MARKETPLACE.md#the-window). The remaining windows (Minos, Calculator and
the rest) still open at one size whatever the text size is.

**Fonts made for reading**: Atkinson Hyperlegible (and Next, and Mono) for low vision, Lexend, OpenDyslexic (and Mono), chosen
in the installer's Font page and in Settings > Appearance > Fonts, for the whole system through fontconfig (the login screen
too). Atkinson Hyperlegible is the system font by default, and Atkinson Hyperlegible Mono for code and terminals
(yggdrasil-theme's fontconfig file, `58-yggdrasil-default-font.conf`; Noto Sans stays a choice). Details: APPS_SETTINGS.md,
INSTALLER.md.

**Settings > Accessibility** (`packages/settings/src/accessibility.rs`, near the top of the
sidebar): text and control size and reduce motion (reduce motion also has the compositor read its settings again, so its
window animations follow), the pointer's size (`ygg-theme cursor-size 24|32|48|64|96`: the compositor at once, programs as
they start, `cursor_size` in appearance.conf), and the compositor's zoom around the pointer with the Win + Alt + = / - / 0 keys
beside it (through yggdrasil-wm; packages/compositor/README.md, "The magnifier"). A High contrast
switch there gives the egui apps a black-and-white palette (`yggdrasil_ui::theme::palette_with`): text and dim text at least
7:1 on every background, lines 3:1, status colours 4.5:1, the chosen accent moved toward white or black until it reads at 7:1,
buttons and fields outlined; `the_high_contrast_palettes_meet_the_contrast_levels` checks every pair on both styles with six
accents. It goes before a colour scheme: with High contrast on every scheme looks the same. It follows the switch without a restart. Text and signs on the accent, and on a red button, are white or near-black,
whichever stands out more (`yggdrasil_conf::contrast::text_on`: 4.2:1 at least on every colour there is), and so is the letter
of a tile that is tinted with the accent (`Palette::tint` and `Palette::on`). Until YGG-603 only the lightest accents, white and
yellow, had dark text: on orange, green and teal it was white, about 3:1. In the usual light style the amber of warnings and
notes has at least 4.5:1 too, on every surface it is written on (`the_light_amber_reads_on_every_surface`); on a selected row,
whose colour comes from the accent, it gives way to the text colour where it would not read (`Palette::amber_on_select`).
Agora's amber-tinted cautions
are written in the text colour, not the grey (`the_amber_panels_read_in_both_styles`), and Settings > Security says in words how
serious each alert is, beside its coloured dot (`an_alert_says_its_severity_in_words`). Sticky, slow and bounce keys, mouse keys
and mono audio are switches there too (item 7 below).

## What each piece does today

| Piece | Toolkit | Screen reader (AT-SPI) | Keyboard only | Notes |
| --- | --- | --- | --- | --- |
| Settings, Minos, admin password box (polkit), keyring-sync | egui/eframe 0.38 | **Yes** (YGG-229, YGG-234, above): the window by its title, egui's own widgets and what Settings and Minos draw by hand (rows that open a page, the on/off switches, Minos's files) by name and state | Tab and arrows work in egui widgets; Tab reaches the hand-drawn rows, switches and files too; in Settings, as in the installer, an open drop-down closes when Tab goes on from it | Settings and Minos checked over AT-SPI (`tests/a11y/settings_a11y.sh`); not with Orca |
| Top bar, dock, start menu, notification toasts, notification pane, tray | custom tiny-skia on layer-shell (`yggdrasil-panel`) | **Yes** (item 1): bar, the list behind its arrow, dock, start menu, pop-ups, kept notifications, the calendar, add-ons' cards and Fylgja | Start menu, both styles: Win, typing, Tab and Shift+Tab, arrows, Enter, Escape ([keys](keys/panel.md)); a finger scrolls its lists. A question's buttons (Allow / Deny) and the carets of long texts in the notification list: Win+N, Down, arrows, Enter. The list behind the bar's arrow, once it is open: arrows, Tab, Home, End, Enter, Escape. Dock, bar, tray and toast buttons: no keyboard path | text size (up to 1.75 times), high contrast and reduce motion (above); the dock's icons keep their own size |
| Lock screen | custom (`yggdrasil-lock`) | **Yes**: its window, the password field and what it says (AccessKit over AT-SPI); its on-screen keyboard's button and keys | Password typing and Enter only | the account's own text size and high contrast; an on-screen keyboard of its own (item 8) |
| Login screen | custom (`yggdrasil-greeter`, the lock's code) | **Yes**: the window "Sign in", the password field, the power buttons with their labels, the session and the account as combo boxes with their names (YGG-92), the box that says what stands in the way of a restart as an alert with all of its words (YGG-558), and what it says (the lock's a11y.rs) | Typing, Enter, Up/Down for the account, F2 for the session, Tab to the power buttons and Enter on them; by touch, drop-downs for the session and the account (item 8) | text size and high contrast when an account shares them (item 4); the lock screen's on-screen keyboard (item 8) |
| Agora | egui (eframe 0.38) | every control by name on every page (YGG-239; its tests check the AccessKit tree; not checked over AT-SPI): an app's row by its name and what it is for, its button as "Get NAME", a list of pages that says which one shows and how many updates wait | Tab reaches every control, with a ring around what has the keyboard, and the page moves to it | |
| Calculator | egui | as above | as above | |
| Notes | egui (eframe 0.38) | every control by name, and a tab's name says when its text is not saved (its tests check the AccessKit tree; not checked over AT-SPI) | Tab and Shift+Tab reach every control (tested); in the text Tab types a tab and Esc leaves the text | |
| Boot menu / installer | GRUB / `yggdrasil-installer` (egui, eframe 0.38) | installer: **Yes** (YGG-269, above): every page by name and state, the step it is on and why Next waits, checked over AT-SPI (`tests/a11y/installer_a11y.sh`); GRUB: none | installer: **Yes** (above): everything with Tab, the arrows, Enter and Space, with a ring around what has the keyboard | Labyrinth's live medium has a boot entry with speech (the console read aloud by espeakup; item 6); Calamares is no longer used (removed from Labyrinth's ISO on 2026-11-07) |
| Compositor features (zoom, sticky, slow, bounce and mouse keys) | Yggdrasil's compositor | | Win + Alt + = / - / 0 for the zoom | The compositor zooms around the pointer (also Zoom in Settings > Accessibility). High contrast is a palette of the egui apps, the panel and the lock and login screens, not the compositor's. Sticky, slow, bounce and mouse keys: item 7 |

## Which property a screen reader sets

`at-spi2-core` 2.62 (what Arch ships) announces that a screen reader is running with the `IsEnabled` property of `org.a11y.Status`; it has no
`ScreenReaderEnabled` property. AccessKit's `accesskit_unix` 0.24 watches `IsEnabled`: the panel, the lock and login screens
and every egui app (eframe 0.38) use it. A newer eframe must keep `IsEnabled`: `tests/a11y/settings_a11y.sh`
fails otherwise.

## Known limitations

1. **Screen readers and the panel:** the bar, dock, start menu, pop-ups and kept notifications are described to screen readers
   (`packages/panel/src/a11y.rs`, AccessKit over AT-SPI), Fylgja's section titles too (bar buttons; the arrow keys move the
   reader's focus along them, YGG-215). The start menu is a dialog
   (YGG-619): the search field, which says which app Enter opens, the pins and all apps as lists (in the Folders style the
   favorites, the folders and the open folder's apps), also what is scrolled out of sight, and the power button with its choices.
   The reader's focus is where the keys are, and a reader's click opens what it is on. The arrow of a
   bar that has no room for everything ([PANEL.md](PANEL.md#when-the-bar-is-full)) is one toggle button, "5 more items, 1 needs
   attention", pressed while its list is open. The list is a menu, "More items", whose rows have the names their buttons have on the
   bar; it takes the keyboard, and the reader follows the arrow keys along the rows. Where there is room for one desktop alone,
   its button is "Desktop 2 of 5" and opens the menu "Desktops". A pop-up's reply
   field (a chat app's notification that takes a typed reply, docs/NOTIFICATIONS.md) is a text field, "Reply to APP", with the
   app's grey text as its description and a "Send reply" button; a reader's click on the field puts typing there (checked by a
   unit test of the tree, not with Orca).
   The other cards that hang open are told whole (YGG-26, `packages/panel/src/told.rs`). The calendar is a dialog with today's date,
   the buttons to the next and the previous month and back, and a list of the month's days. An add-on's card is a dialog under
   its title: its lines and texts, its buttons, rows and tabs by name, a stepper as "Less" and "More" with what they change, and a
   field as a text field with what is in it. A countdown is told in whole minutes. Fylgja's open section is a group, "Fylgja,
   Controls" to "Fylgja, Power": the values it shows as text (all of Stats, for example), its switches with their state, its
   sliders with their level. The small card with the music is "Now playing". What a reader's click opens has the keyboard, so
   Escape closes it and a field can be typed in. On an add-on's card Tab and the arrows go through the buttons, and the reader
   follows them.
   The countdown before a restart, a shutdown or a sign-out (YGG-652) is an alert: the reader says at once how long it takes, that
   Escape cancels and that Enter does it now, says the time left again at 20 and 10 seconds, and has the focus on the button that
   Enter presses.
   `tests/a11y/panel_a11y.sh` checks it with the panel on Yggdrasil's compositor in its headless mode and an accessibility bus
   of its own (at-spi2-core's launcher and registry, never the desktop's): the tree as a screen reader reads it from the
   registry (the bar's buttons and an add-on of the test's own, the dock, a notification's pop-up and the kept list, the
   "click" action on every button), a reader's click on the start button opening the start menu, the menu's search, pins, apps
   and power choices by role and name in both styles, worked by the keys and by a reader's click, the reader's focus
   following the arrow keys onto a Fylgja section title, a waiting question's buttons in the kept list, answered by a
   reader's click on the list's own button (at once, where a mouse waits half a second) and by the keyboard with the reader's
   focus following, and the caret of a text longer than its row, pressed the same two ways, whose name says whether the whole text
   shows, and the arrow of a crowded bar: its number and its state, the list's rows by name, a reader's click on one, and the
   reader's focus on the row that the keys reached; the calendar with its days and its months, a test add-on's card, pressed and
   typed in by a reader's click, and Fylgja's Controls and Power. The panel under test reads only the test's integration files
   (`YGGDRASIL_PANEL_ADDONS`), never the computer's add-ons or its security monitor. With the panel's screen-reader support off (`YGGDRASIL_A11Y=off`) every check
   of the tree fails.
2. **The lock screen speaks** (YGG-27; `packages/lock/src/a11y.rs`): a screen reader finds its window
   ("Screen locked"), the password field ("Password for NAME"; never what was typed, nor how much) and a log it reads out as it
   comes: "Screen locked. Enter your password" when the screen locks, "Checking" when a password's check takes longer than half
   a second, "Wrong password" after each wrong one. While a reader
   listens, each also plays a short sound (freedesktop's dialog-information and dialog-warning, through pw-play or paplay).
   `tests/a11y/lock_a11y.sh` checks it as panel_a11y.sh does, with the lock's test build typing a wrong password. Both tests run in CI (the `compositor-headless` job). Not heard with Orca on a real session yet.
3. **No keyboard path to the dock, bar, tray and toast buttons:** they are mouse-only, and so is the arrow of a full bar, though the
   list it opens has the keyboard. The Allow / Deny prompts of "Ask before
   connecting" are answered with the keyboard in the notification list, where a text longer than its pop-up is read to its end too
   (Win + N; [NOTIFICATIONS.md](NOTIFICATIONS.md)).
4. **Text size, reduce motion and high contrast** (Settings > Accessibility) apply to the egui apps (Settings, Minos, the
   password box, Calculator, the keyring tool), and to the panel and the lock screen (above). With reduce motion, text that
   scrolls when it does not fit (the video player's title, `yggdrasil_ui::marquee`) stays still and ends in "…", the whole
   text in its tooltip; screen readers always get the whole text. The
   panel grows at most 1.75 times (the egui apps 2.5); the dock's icons keep their own size; the snap assist and the zones
   sheet (drawn on the windows' own places) and the spotlight do not grow. A text size changed while a menu is
   open closes it. The login screen follows the text size and high contrast once an account turns on "Use these at the login
   screen too" there (a copy root keeps for the login screen, [LOGIN_SCREEN.md](LOGIN_SCREEN.md)).
5. **High contrast reaches the egui apps, the panel and the lock and login screens** (item 4); in the panel it is black and
   white whatever the style (the light style too). GTK and Qt programs keep their own themes; only the
   window buttons GTK programs draw follow it ([THEME.md](THEME.md#window-buttons)). The pointer's size is in
   Settings > Accessibility.
6. **Orca, Speech Dispatcher and eSpeak NG come as the optional component `accessibility`** (and in the "everything" preset), not
   by default. Win + Alt + S starts or stops Orca (`yggdrasil-screen-reader`) and says how to install it when it is missing.
   Labyrinth's installer offers the component under "Accessibility", ticked by itself when the live medium was started with its
   boot entry with speech (`accessibility=on` on the kernel command line: the installer's `chosen_if_cmdline`, INSTALLER.md);
   it can be unticked. That boot entry reads the text console aloud (archiso's units with espeakup, on the live medium only);
   it has not been tried by booting an ISO yet. There is no braille support.
7. **Sticky, slow and bounce keys, mouse keys and mono audio: built 2026-12-29** (Settings > Accessibility, all off by default).
   The compositor does the keys (`packages/compositor/src/accesskeys.rs`, read from input.conf), so they work for its shortcuts, in
   every program and on the lock screen:
   - *Sticky keys:* Shift, Ctrl, Alt, AltGr or Win pressed and let go by itself counts for the next key or click. Pressed
     twice it stays until it is pressed again; Win pressed twice opens the start menu instead. Held with another key a modifier is an
     ordinary one. Which are held is said in the bottom left corner of every screen for as long as they are ("Shift", "Ctrl stays on"),
     over the lock screen too.
   - *Slow keys:* a key counts after it was held for the time set (300 ms, 100 to 1000). *Bounce keys:* the same key is not heard
     again within the time set after it was let go.
   - *Mouse keys:* while Num Lock is off, the number pad moves the pointer, faster the longer a key is held; 5 clicks, + clicks twice, 0
     holds the button, the point lets it go, and / * - choose the left, middle or right button.
   - *Mono audio:* WirePlumber's own setting for every output of a sound card or a Bluetooth headset.

   The login screen has sticky, slow and bounce keys once an account turned on "Use these at the login screen too"
   ([LOGIN_SCREEN.md](LOGIN_SCREEN.md)); the line under the field says which modifier is held.

   Missing: mouse keys need a number pad, and the login screen has none; the on-screen keyboard's keys go past them. The magnifier zooms around the pointer (Win + Alt + = / - / 0, and Zoom in Settings >
   Accessibility); the window switcher's cards, a full screen game drawn opaque and the pointer itself are not magnified.
8. **On-screen keyboard:** wvkbd (Agora's "On-screen keyboard") shows in tablet mode on a 2-in-1 while no keyboard is plugged in
   ([LAPTOP.md](LAPTOP.md), "Tablet mode and rotation"). The lock and login screens draw their own field, which wvkbd cannot type into, so
   they draw a keyboard of their own, shown by the button beside the field (and, on the lock screen,
   at once in tablet mode with no keyboard plugged in): digits, letters, Shift, a page of symbols, Backspace, Space and Enter,
   pressed with a click or a tap, with the account's text size and high contrast; no key shows that it was pressed, and screen
   readers get the keys as buttons by name, never what was typed (LOCKSCREEN.md, LOGIN_SCREEN.md, "On-screen keyboard").
   The login screen's other keys have a finger's way too (YGG-92): from the first touch on it shows drop-downs top left for the
   session (F2's list) and, with several accounts, the account (Up and Down's), opened and picked with taps, drawn with the
   power buttons' size, text size and high contrast; screen readers get them as combo boxes ("Session", "Account") whose
   options a reader's click picks (LOGIN_SCREEN.md, "Session and account by touch").
   **On demand**: Win + Ctrl + O (as on Windows; the compositor's action `osk`) and the top bar's
   keyboard button (the bar add-on "On-screen keyboard", shown while wvkbd is installed) show wvkbd, and hide it again. Both
   run `yggdrasil-osk` (packages/laptop): on a 2-in-1 it tells the tablet watcher, which starts and ends wvkbd as it does in
   tablet mode (an on-demand choice holds until the laptop is folded or opened again); on a computer without tablet mode
   `yggdrasil-osk` keeps wvkbd itself, with the watcher's own code, until the next press. Without wvkbd a notification says
   "No on-screen keyboard is installed. Install "On-screen keyboard" from Agora". The password box (polkit, an egui window) has a
   **Keyboard** button while wvkbd is installed: wvkbd types into its field through the compositor's virtual keyboard. Proof:
   in packages/laptop the watcher's toggle over tablet mode
   (`the_keyboard_on_demand_toggles_over_what_tablet_mode_says_until_it_changes`) and the holder
   (`without_a_watcher_the_keyboard_is_held_until_it_is_pressed_again`), with `sleep` standing in for wvkbd, and the lock's
   question `keyboard?` on the watcher's socket; Win + Ctrl + O starting `yggdrasil-osk` on the headless compositor
   (tests/keys.rs). Not tried on a real 2-in-1; the password box's button is not covered by a test.

## Already fine

- Status is not shown by colour alone: Minos's Proton Drive marks differ in shape (cloud, check, arrows, cross), the sync badges likewise.
- The start menu opens with the Win key, and the keyboard reaches everything in it, in both of its styles.
- Critical notifications and questions that wait for an answer show through Do not disturb and over a full-screen window
  ([NOTIFICATIONS.md](NOTIFICATIONS.md), "Full screen, and what always shows"). A question does not run out while I look for it: it
  stays on screen, or in the list with its buttons, for as long as its program waits.

## How to verify (needs a person, about 30 minutes)

1. `sudo pacman -S orca speech-dispatcher espeak-ng` (or install the `accessibility` component in Settings > Apps > Optional software).
2. Start Orca (`orca`), open Settings and Minos with the keyboard only; check that rows, switches and buttons are announced by name.
3. Open the start menu with Win; the bar, the dock and notifications are read (limitation 1 says what is not).
4. Lock the screen (Win + L): "Screen locked. Enter your password" is read; unlock it with the keyboard (limitation 2).

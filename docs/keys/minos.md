# Minos keyboard shortcuts

Not tried by hand on a keyboard yet; the build and unit tests pass.

**Tabs:** Ctrl+T new, Ctrl+W close, Ctrl+Shift+T reopen the last closed tab (20 are remembered), Ctrl+Tab / Ctrl+Shift+Tab next / previous (wraps around), Ctrl+1..8 that tab, Ctrl+9 the last, Ctrl+Shift+W close the window.

**With the mouse:** drag a tab along the tab strip to move it; drag it out of the window (let go outside it) and it opens in a new Minos window of its own (`minos --window FOLDER`; that window keeps no tabs for next time, so the main window's stay). Favorites in the sidebar are dragged up or down to a new place (a line shows where); right-click still has Move up / Move down / Remove. The well-known folders (Desktop, Documents, Downloads, Music, Pictures, Videos, Home, and a "3D Objects" folder in home) have their own pictures in Favorites (icons.rs `paint_special`); a folder given a colour keeps the coloured folder.

**Selecting several:** a click selects one, Ctrl+click adds or removes one, Shift+click takes everything from the last click.
A drag from empty space (between or below the files, in both views) draws a box and selects what it touches as it moves;
with Ctrl held it adds to what was selected. With a finger: tap twice and drag on the second tap to draw the box (one finger
dragging scrolls, as before). A drag that starts on a file still moves or copies it.

**Moving:** arrows, Home, End, PageUp, PageDown move the selection (Shift extends it). In the details list Left goes to the parent folder and Right enters the selected folder; in the gallery the arrows move across the grid. Enter opens (a file opens in its default app; on Labyrinth OS through its app launcher, so the app's own rules, such as a viewer's network on "ask", apply as they do from the dock). Alt+Left / Alt+Right back and forward, Alt+Up or Backspace up. Tab switches between the two panes.

**Finding:** just start typing a name to jump to it (the same letter again cycles); Ctrl+F searches, Ctrl+L edits the address.

**Files:** Ctrl+C / X / V, Ctrl+A, F2 rename, Delete trash (for good, in the trash itself), Ctrl+Shift+N new folder, Alt+Enter properties, F3 preview, F5 reload, F11 full screen.

**The top of the window** (laid out like the Files app's): the tabs in the title strip (+ for a new tab); under them the
navigation row: back, forward, up, refresh, the address bar (click it to type a path: Enter goes there, Esc cancels), the
favorite star, the sidebar button (folds the sidebar away; also Menu > Sidebar) and search. Over the list, the command bar: New
(a menu: Folder, File), Cut, Copy, Paste, Rename, Share, Delete and Properties on the left; Filter (only names with the letters
typed are shown, until you leave the folder; Esc clears it), Sort (name, date modified, size; up or down), Group (by type, date
modified or size, as Windows groups them: Today, Yesterday, Earlier this week ...; or none), the layout (details or gallery) and
the preview pane on the right. A button that does not apply is greyed (Paste with nothing to paste, Rename unless exactly one
item is selected, everything that changes files in This PC or inside an archive); every button's tooltip names its shortcut.
Share is greyed: the system has no file sharing service. In the trash folder the New button is not there: **Empty Trash**
(**Empty Recycle Bin** in the Windows-style layout) stands in its place while the trash holds something, and so does the same
entry in the right-click menu of the empty area of the list (nothing is made or pasted in the trash). It asks once ("Delete N
items for good? This cannot be undone", Cancel chosen first), then deletes the items that were in the trash when it asked
(the N in the question; something trashed while it asks stays) and their records (`Trash/files`, `Trash/info`) in the
background; an item that cannot be deleted is named in the status line and the rest still goes. A record left without its item
is removed too, once it is older than a minute (the record of an item being trashed at that moment is written before the item
arrives, so a younger one is left alone); names that are not UTF-8 find their record byte for byte. `minos
trash: --empty-trash` (the dock's Empty Trash) shows only a small pop-up with that question and **OK** / **Cancel** (Cancel
chosen first), loads no file window, and on OK deletes the counted items with the same code; when something could not be
deleted, the pop-up stays open, names each item with the reason, and **OK** closes it. In the trash, **Delete** (the key, the
trash button on the bar and the right-click entry) deletes the selected items for good after one ask in the same style (Cancel
chosen first; "Delete N items for good? This cannot be undone", and one item is named), removing each item and its record;
links are removed as links, never followed, and a `files` or `info` folder that is itself a link is refused. A read-only item (a folder without the write bit, or without read or search permission, that you own) is deleted too: the permission is given back to that folder first, only inside `Trash/files` and never through a link; a folder owned by someone else is named with its owner and left. **Restore** (a
button on the bar and an entry in the right-click menu, there only: elsewhere it is not shown) puts each selected item back
where its `Trash/info/<name>.trashinfo` says (`Path=`, percent-decoded; a relative one is against the trash's own mount, as the
freedesktop trash specification has it; the home trash only), makes missing folders on the way and removes the record after each
success. The move is one step the kernel makes only if the place is free (`renameat2` with `RENAME_NOREPLACE`), so a file
created there a moment earlier is never replaced; the conflict is named in the status line, the item stays in the trash and the
others carry on; any other failure is named the same way. When the place is on another filesystem than the trash, the item is
copied into a private hidden folder next to the place (`.minos-restore-…`; files, folders with what is in them, links kept as
links, permissions and times kept), checked against the original, written to the disk (every file and folder synced), moved to
the place in one step that fails if the place is taken, the folder above synced, and only then removed from the trash with its
record; if any step fails, only that private copy is removed (read-only folders in it too, and a copy that cannot be removed is
named), the trashed item stays whole, and whatever is at the place is never touched. A folder opened from the trash shows what was inside it: there **Delete** also deletes
for good after the same ask (never through the normal trash; a link on the way is not followed), Restore is not offered (those
items have no record of their own: restore the folder), and in the trash and in such a folder Cut and Paste are not shown, in
the bar, the right-click menu or by Ctrl+X and Ctrl+V. Code: `empty_trash`, `delete_from_trash` and `restore_from_trash` in
`src/fileops.rs`. **Known limitations:** only the home trash (`~/.local/share/Trash`) is shown, emptied and restored from;
the trashes on other drives (`.Trash/<uid>` and `.Trash-<uid>` at a drive's top) are not. A restore to another filesystem
that cannot move a file without the risk of replacing one (no `RENAME_NOREPLACE`) fails and leaves the item in the trash. In split view each pane has its own tabs, navigation row and command
bar, and a narrow pane puts Sort, Group, the layout and the preview pane in one menu. Code: `src/topbar.rs`, the rules in
`src/commandbar.rs`, Group by in `src/grouping.rs`.

**The details list and the preview pane fit without scrolling sideways:** Date modified, Type and Size start just wide enough
for the folder's longest date, type and size (and their headings), and Name takes the rest of the pane. Dragging a column's edge
keeps that width for the session; a folder whose widest values differ starts fitted again. The preview pane opens at its
narrowest, measured from its text (the details' labels and a date on one line, so a larger text size widens it), and keeps the
width it is dragged to. The sidebar's width is kept the same way: both widths are saved with the rest of Minos's state
(`sidebar_width` and `preview_width` in `~/.config/minos/state.json`, written once a drag of the pane's edge ends) and come
back on the next start. Only a dragged width is saved: a pane that opens narrower in a narrow window leaves the remembered width
as it was. A saved width that is not a number (null, text), is outside the pane's limits (sidebar 140 to 480, preview from its
narrowest to 520) or would take more than 40 % of the window falls back to the default (the sidebar's 230, the preview's
narrowest), and the rest of the file is read as usual; a file from before, without the value, does the same. Code:
`fitted_widths`, `preview_min` and `pane_dragged` in `src/main.rs`, `sidebar_width_for`, `preview_width_for` and `PaneDrag` in
`src/state.rs`.

**Properties** (Alt+Enter, the wrench, or right-click > Properties): name, type, size, where it is, when it was made and changed, its permissions in
letters and words, and its owner; with nothing selected, the folder's. A folder's size (and several items') is counted on a
thread by the status bar's walker (`src/foldersize.rs`); on a network or cloud drive it is not counted (it would fetch every file). Code: `src/props.rs`.

**Cloud Storage** (the sidebar): only what has been added, and nothing at all (no heading, no Manage link) before that: Proton
Drive once it is signed in or added in Settings (or its folder holds a synced copy), and every cloud drive added in Settings >
Cloud Storage (packages/clouddrives). Whether Proton Drive was added is read from Settings' list and rclone's config
file at start and when Settings changes something, never on the frame. A mounted drive, or a sync app's folder that is there, opens on a click; a drive that is not mounted is
greyed and mounts on a click or with right-click > Mount (and opens once it is up); right-click > Unmount, and Manage cloud
drives opens the Settings page. A green dot is a mounted drive, a red one an error (the tooltip says which). The list follows
Settings without a restart; whether a drive is mounted is read from the mount table every few seconds on a thread. Code:
`src/cloudside.rs`.

**Proton Drive's start with uploads waiting.** rclone's full cache keeps every unfinished upload and looks each one up on the
remote before the mount is announced as ready; with hundreds of files Proton keeps refusing ("a draft exists") that outlasted
systemd's start limit and the mount never came up. `proton-drive.service` therefore runs `minos-cloud park-uploads` before
rclone: more than 50 waiting uploads are moved to `~/.cache/minos-parked-uploads` (data file moved, cache record dropped), so the
mount is up within seconds. `minos-cloud resume-uploads` (ExecStartPost) then writes them back through the mount, 20 every 5
seconds, removing each parked file only after its copy was written; a stop leaves the rest parked for the next start. A file
in the mount that is newer than its parked copy (edited while the copy waited) is kept, and the parked copy goes next to it as
"name (conflict from 2026-12-08 13.21).ext" (the parked copy's time, UTC). A file deleted from the drive after it was parked
cannot be told apart from one that never got there, so it comes back. A mount that is still working through a crowd of uploads,
waiting in the cache or parked, says so in Minos instead of "sign in again". Code: `src/held.rs`, tested with a made-up cache
(`cargo test held`).

**Drafts Proton refuses.** An upload that was cut off leaves a draft on Proton, and the next upload of that file is refused ("a
draft exists") unless rclone's `protondrive` remote sets `replace_existing_draft = true`; without it the file waited in the
cache, was parked and resumed at every start. Minos's sign-in writes it into the `proton` remote, and the mount's unit runs
`minos-cloud proton-defaults` before rclone, which adds it to a `proton` remote made earlier that lacks it (a value already
there, an encrypted config or no remote are left alone; nothing from the file is printed). Code: `ensure_replace_draft_at` in
`src/cloud.rs`, tested with a made-up config.

**Menu > Settings...** (Minos's own settings, in a window over Minos): where it
opens, Browsing (search inside subfolders, show hidden items, and Proton Drive's file marks once Proton Drive was added), the
see-through window and how solid it is, and a button to Settings > Cloud Storage. Each change is saved at once into the
desktop's settings file (read again first, so another program's changes stay) and every open Minos window follows within a
second. Code: `src/settings_win.rs`.

**Where it opens:** Menu > Settings... sets the first window (Home or where you left off), a window opened while another is open (Home or a copy of that window's folder) and a new tab (Home or a copy of the current tab). Open windows list their folder in $XDG_RUNTIME_DIR/minos/.

**Right-click > Scrub location sounds** (on one file with sound in it: an audio file, or a video with an audio track): Heimdall's
`heimdall-scrub` writes a copy beside it, "name (scrubbed).ext" ("name (scrubbed 2).ext" when that is taken; the original is never
changed or replaced), without the sounds that can place or date the recording (aircraft overhead, mains hum) and without the
file's hidden information (dates, places, the device). The picture of a video is copied untouched. A small window shows how far it
is, with Stop; then Done (Show opens the folder with the copy selected) or Failed with the reason, and the status line says the
same. A stopped or failed scrub leaves no copy behind. Whether a file has sound is read from its content, not its name: its first
bytes, and for a video ffprobe (3 seconds at most), only once the menu is opened on it; while that runs the entry is greyed. The
entry is there only when heimdall-scrub is installed, for one file at a time, and not inside an archive or for a cloud file not
downloaded yet. Code: `src/privacy.rs` (the menu's Privacy entries; the place for more of them) and `start_scrub` / `poll_scrubs`
in `src/main.rs`.

**Right-click > Remove hidden info** (on one file Heimdall's `heimdall-strip` can clean: photos, videos, music, PDFs,
Office and LibreOffice documents, ZIP files): it writes a copy beside it, "name (clean).ext" ("name (clean 2).ext" when that is
taken; never over a file, the original never changed), without what is hidden in it: the place a photo or video was taken (GPS),
the camera or phone, the author, the company, who changed it last, the template's path, comments and dates. The window lists what
was removed, with Show; when nothing was hidden it says so and no copy is made; a stopped or failed one leaves no copy. Whether
a file can be cleaned is asked of `heimdall-strip --can FILE` (it reads the first bytes) once the menu is opened on it; while that
runs the entry is greyed. The entry is there when heimdall-strip is installed and Settings > Security > Privacy > "Remove hidden
info in Minos" is on (the default; `remove_hidden_info` in `~/.config/heimdall/privacy.json`). Minos runs `heimdall-strip --json
IN OUT` (argv, never a shell) and reads its one JSON line. Code: `src/privacy.rs` and `start_strip` / `poll_strips` in
`src/main.rs`.

**Extracting an archive** (right-click > Extract here / Extract to a new folder): each archive is a transfer in the same list
the copies use (the bottom bar's line and bar, the panel above it): its name, the bytes unpacked of the total, the speed, the
time left and a Cancel button; it waits its turn behind other transfers. The new folder has the archive's name; when all that
comes out is one folder or one file, that goes beside the archive without a new folder. What is copied inside an open archive and
pasted elsewhere, or dragged out of it, is the same kind of transfer (always a copy; a file lands in the folder by itself, a
folder with the folders it is in). The total is the unpacked size in the archive's own listing (`7z l -slt`, read first; the bar
says "reading the archive" meanwhile). An archive with a password is refused before it starts ("This
archive needs a password (not supported yet)"). The bytes done are what has
come out so far: the worker thread measures the hidden folder the tool unpacks into (`.minos-extracting-*` inside the destination) about every
500 ms, less often when the tree is so big that measuring takes long (measuring never takes more than a fifth of the time), so the window
never walks it. When the listing cannot be read the total is unknown: the bar then only slides, and the line shows the bytes
so far and the time elapsed. A compressed tar (`.tar.gz`, `.tgz`, `.tar.xz`, `.tar.zst`, `.tar.bz2`, and a single compressed
file) always has an unknown total: 7-Zip lists it as the one `.tar` inside, with a size gzip keeps modulo 4 GiB. The work goes through Heimdall's file guard for ZIP, tar and the single-file compressions, else
7-Zip (see below), always into that hidden folder and then moved into place (a name that is taken gets "name (2)"; each move is made with
`renameat2(RENAME_NOREPLACE)`, so nothing that appears there meanwhile, not even a link that points nowhere, is replaced; a
move that fails partway names what was already moved). Cancel kills the tool and everything it started (it runs as a process
group of its own), removes the hidden folder, and removes the new folder when Extract to a new folder made it and it is still
empty; so does any failure or refusal. Files that were in the destination are never touched. Quitting Minos cancels a running
extraction or copy and waits up to 3 s for it to stop; the tool is also started with `PR_SET_PDEATHSIG`, so a Minos that is
killed leaves no tool unpacking on, and the hidden folders a killed Minos left (`.minos-extracting-PID-N` of a process that is
gone; never a link) are removed the next time something is extracted into that folder. When it ends the status line says
"Extracted NAME" (or "Extracted to FOLDER"), "Stopped extracting NAME", "Not unpacked: NAME" for a refusal (its reason is in
the pop-up below; the panel's line says only "Not unpacked"), or the reason it failed, which is listed in the panel
too (the pointer on its line shows the whole of a long one). Code: `take_out` in `src/archive.rs`, the transfer and what the
status line says in `src/transfers.rs` (`Job::extraction`, `Extracted::said`), `start_extract` and `poll_transfer` in
`src/main.rs`. Tests: `cargo test archive` and `cargo test transfers` in packages/minos (a made-up archive of eight files, a
stand-in for the file guard that unpacks slowly, a stand-in's refusal, an unknown total, Cancel).

**One file out of an archive** (pasted, dragged out, extracted or opened) gets the checks a whole archive gets (YGG-527). Out of
the formats the file guard unpacks, the guard takes that file alone (`extract --file`, HEI-118): every name in the archive is
checked, the same limits count, the virus scanner looks at the file, a refusal has the pop-up below and a file that was not
fully scanned the note in amber. A folder, or several items at once, are one run over the whole archive: its size is then the
total, and all of it counts against the limits. It is one run because the virus scanner has to load its signatures for each
one where its service (clamd) is not running, which takes about ten seconds; when everything is out and it still looks, the bar
says "Heimdall is checking it…". A Heimdall from before HEI-118 cannot take out one file: it unpacks the whole archive with the
same checks, and Minos keeps the one file. (Only the tar inside a compressed tar cannot be had from it: Minos then says that
Heimdall has to be updated.) Code: `take_out` and `guard_extract` in `src/archive.rs`.

**Which archives Heimdall checks.** Heimdall's file guard unpacks ZIP, tar, and a tar or a single file compressed with gzip, xz,
zstd or bzip2. It gets everything that is named like one of those, .jar, .apk and .cbz included (they are ZIPs), and everything
that is one under another name, such as a .cbr or .7z that is really a ZIP. For that Minos goes by what 7-Zip takes the file
for (the `Type` in its listing), because 7-Zip opens a ZIP under any name, also behind a few bytes of something else. What the
guard then cannot open is refused with its pop-up and never handed to 7-Zip: a .zip or .cbz that is really a 7z ("Heimdall does
not open 7z archives"), or a ZIP behind other bytes ("it is not an archive Heimdall can open"). Given its right ending, such a
7z or RAR goes to 7-Zip like the other formats (ISO, deb, rpm and more), and nothing of those is checked; without Heimdall that
is so for all of them. Office documents (.docx, .odt) are ZIPs too, but Minos does not go into them: they open in their program.
Code: `Listing` and `guarded_format` in `src/archive.rs`.

**The file in a .gz** (or .xz, .zst, .bz2) is named after the archive: `notes.txt` for notes.txt.gz, `pack.tar` for pack.tgz, in
the list, when it is opened and when it is extracted. The header of a .gz can store another name, which 7-Zip would use. Minos
does not: the guard checks the file under the archive's name (a program that is called a .pdf is refused), so a name put on it
afterwards would not have been checked.

**Opening a file in an archive** (a double-click, Enter, or right-click > Open) takes it out in the same way and opens the copy.
Each opening has a new folder of its own (`~/.cache/yggdrasil/minos-open/PID/N`), so it is always the file out of this archive
that opens and never one of the same name out of another (YGG-534). The copy can only be read and nothing can be saved beside
it, so a program that is asked to save offers another place; the status line says "readme.txt is a read-only copy out of a.zip:
to keep changes, save them as a file of your own". A file that unpacks to more than 256 MiB is not opened from inside the
archive (Extract is there for it). The size is the one in the archive's listing; for a .gz that is only its last four bytes, which
can be anything, so there the guard counts what comes out. The copies of a Minos that has ended are removed the next time something is opened out of an
archive. One that somebody changed all the same is kept: Minos writes down what it put into the folder (`N.was` beside it: the
file's number, size and time), and when the file was written over or replaced, or another one is beside it, the folder is moved
to `minos-open/kept-PID-N`, the status line says so once, and Minos never removes it. A Minos from before this put everything it
opened into `minos-open/PID`: that folder is kept when something in it is newer than the folder itself. A file to open does not
wait behind a long copy, it runs beside the transfers, one at a time. Nothing of it shows for the first half second; after that
the bar says "Opening readme.txt from a.zip" and the panel has Cancel for it, and once the file is open the line is gone (a
failure and the note in amber stay). Code: `src/opening.rs`, `push_aside` in `src/queue.rs`. Tests: `cargo test opening`.

**The window goes on while an archive is read** (YGG-378). An archive is listed on a thread of its own, as every folder is, and
what is taken out of one is a transfer. For half a second nothing is said; after that the list says "Reading the archive: PATH" (for a folder on a slow drive
"Waiting for the drive to answer: PATH") with **Cancel**, which goes back to where you were and stops that 7-Zip. The listing of
the last archive is kept until its file changes, so going around in it does not run 7-Zip again. Whether `x.zip` is an archive or a
folder of that name is asked of the disk each time, so an archive that was gone and is there again opens, and a folder that takes
its name is a folder. Only a network or cloud drive is not asked by the window: there what its last listing found counts, and
before that the name. A made-up archive of 200,000
files was there after about a second; the window was held for 0.2 seconds, once, to draw it. Code: `Pending` and `list_folder` in
`src/main.rs`, `list_until` and `split` in `src/archive.rs`. Tests: `cargo test out_of_archive` (a stand-in for 7-Zip that takes
ten seconds, an archive of 50,000 files, and one that was gone for a while).

**When the file guard could not do the work** (YGG-515), that is a failure and not a refusal: no pop-up, and never "Heimdall
refused it". It is a full disk or too little room on it, a folder that could not be made, a sandbox or a decompressor (xz, zstd,
bzip2) that could not start, or an archive that cannot be read (the guard's exit 2). The reason is in plain words, without
system error numbers or the hidden folder's name, and a want of room says what to do: "Heimdall's file guard could not unpack
it: the disk is full. Free some space on that disk, or unpack it on one with more room". A Heimdall with HEI-102 marks these
answers itself (`kind` "write"); an older one calls them "other", like a damaged archive, and there Minos knows them by how
their reason begins (`OLDER_GUARD_FAILURES`). Code: `guard_extract` and `could_not_unpack` in `src/archive.rs`.

**Files not fully scanned** (YGG-515): the virus scanner has limits of its own, so a very large file is unpacked without all of
it having been checked. The bottom bar then says so once, in amber beside "All transfers done": "1 file not fully scanned". A
click on it opens the panel, where each of those files is listed under its archive ("Unpacked, but not fully scanned for
viruses"; the pointer on a line shows where the file is). It is a note: the files are there, nothing is held back, and it goes
when the list is cleared. A Heimdall with HEI-100 says `"scan": "partial"`, which also covers a file the scanner gave no answer
for among others it did; with an older one Minos goes by each file's own `clamav` "not-fully-scanned". When the scanner was not
there at all (every file "unavailable") nothing was scanned partly and nothing is said. Code: `not_fully_scanned` in
`src/archive.rs`, `Progress::unscanned`, `finish_extract` and `bar` in `src/transfers.rs`.

The tests of both, and of the refusals below, use what the older and the newer `heimdall-fileguard` really answered, kept in
`packages/minos/tests/fixtures/fileguard_answers.txt`.

**When Heimdall's file guard refuses an archive** (YGG-367), a pop-up in the middle of the window names the archive and the
reason in plain words, from the fields of the guard's `extract --json` document (`kind`, `limit`, `value`, `max`, `allowable`):
"This archive is over the 512 MiB limit" (the guard's `value` is where it stopped counting, never shown as a size; when
Minos's own listing gives the total, and it is no compressed tar, "This archive unpacks to 7.2 GiB, over the 512 MiB limit"),
"One file in this archive is over the 256 MiB limit" (`file-size`), "This archive unpacks to more than 100 times its own
size", "This archive holds more than the 10000 files and folders allowed" (`entries`, for a tar and a ZIP alike). Sizes are
1024-based and labelled MiB and GiB. Only a refusal of `kind` "bomb" with a `limit` and `allowable` true has **Allow**
and **Don't allow**: Allow runs that one extraction again with `--allow-large` (or opens that one file, also over the 256 MiB
for opening; the guard still checks every file, and refuses
again, with only OK, when the caps stop it; an archive already known to be over those caps, such as a ZIP of more than 100,000
entries, has only OK from the start); before that run Minos compares the listing's total with the free space on the
destination and says so instead of starting when it does not fit; it is never remembered, so the next archive, or this one
another time, asks again. A name that escapes, a trick, a file the checks refused or a damaged archive (`escape`, `trick`, `scan`, `other`) show only
the reason and **OK**. Esc is Don't allow or OK. Don't allow leaves nothing: the guard removes what it wrote and Minos its hidden
folder, and the status line says "Not unpacked: NAME". Several refusals ask one after the other. Code: `Refusal`, `guard_extract`
and `ExtractSpec::allow_large` in `src/archive.rs` (the refusal also goes into `Progress::refused`), `Extracted::refusal` in
`src/transfers.rs`, the pop-up in `src/refused.rs`, `poll_refusals` in `src/main.rs`. Tests: `cargo test refus` in packages/minos
(`MINOS_FILEGUARD` stands in for the guard: a bomb refusal, Allow with `--allow-large`, Don't allow, an escape without Allow).

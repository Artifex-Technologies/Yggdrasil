# Minos keyboard shortcuts

Not tried by hand on a keyboard yet; the build and unit tests pass.

**Tabs:** Ctrl+T new, Ctrl+W close, Ctrl+Shift+T reopen the last closed tab (20 are remembered), Ctrl+Tab / Ctrl+Shift+Tab next / previous (wraps around), Ctrl+1..8 that tab, Ctrl+9 the last, Ctrl+Shift+W close the window.

**With the mouse:** drag a tab along the tab strip to move it; drag it out of the window (let go outside it) and it opens in a new Minos window of its own (`minos --window FOLDER`; that window keeps no tabs for next time, so the main window's stay). Favorites in the sidebar are dragged up or down to a new place (a line shows where); right-click still has Move up / Move down / Remove. The well-known folders (Desktop, Documents, Downloads, Music, Pictures, Videos, Home, and a "3D Objects" folder in home) have their own pictures in Favorites (icons.rs `paint_special`); a folder given a colour keeps the coloured folder.

**Selecting several:** a click selects one, Ctrl+click adds or removes one, Shift+click takes everything from the last click.
A drag from empty space (between or below the files, in both views) draws a box and selects what it touches as it moves;
with Ctrl held it adds to what was selected. With a finger: tap twice and drag on the second tap to draw the box (one finger
dragging scrolls, as before). A drag that starts on a file still moves or copies it: let go on a folder, a tab, a favorite, a
drive or a part of the address bar, it goes there; let go on the Trash, it is deleted as with Delete.
Held over a folder, a place in the sidebar or a part of the address bar for a moment (0.8 seconds), the file opens it, and so on as
deep as wanted; a tab comes to the front after half a second. Let go on the empty space of the list, it goes into the folder that is
open. Escape, or letting go where nothing takes files, brings back the folder and the selection from before the drag. The Trash,
an archive, a disk that is not open yet and the dragged folder itself do not open this way. The same holds for a finger and for
files dragged in from another window, which can also be let go on the sidebar, a tab and the address bar. Code: `src/springs.rs`.

**Moving:** arrows, Home, End, PageUp, PageDown move the selection (Shift extends it). In the details list Left goes to the parent folder and Right enters the selected folder; in the gallery the arrows move across the grid. Enter opens (a file opens in its default app; on Labyrinth OS through its app launcher, so the app's own rules, such as a viewer's network on "ask", apply as they do from the dock). Alt+Left / Alt+Right back and forward, Alt+Up or Backspace up.

**Tab** goes from one control of the window to the next, Shift+Tab back, with a ring around the one it is on. The files are one stop:
the ring is around the file the arrow keys are on, and from there Tab goes on. In split view Tab goes from one pane's files to the
other's, and Shift+Tab to what is before them. While the ring is on a button or a heading, Enter and Space press it; a click anywhere,
or Tab back to the files, gives them the keys again. Code: `src/stop.rs`. Tests: `cargo test stop_tests` in packages/minos.

**Finding:** just start typing a name to jump to it (the same letter again cycles); Ctrl+F searches, Ctrl+L edits the address. `minos --search TEXT` opens a window
of its own with the home folder and everything in it searched for TEXT.

**Files:** Ctrl+C / X / V, Ctrl+A, Ctrl+Z takes back the last change and Ctrl+Shift+Z (or Ctrl+Y) does it again, F2 rename, also several at once (not in the trash), Ctrl+D put in the drawer, Delete trash (for good, in the trash itself), Ctrl+Shift+N new folder, Alt+Enter properties, Space a large look at the file, F3 preview, F5 reload, F11 full screen.

**Every action:** Ctrl+Shift+P lists everything Minos can do here, each with its keys: what the right-click menu has for the chosen
files, its submenus and one's own actions too, then making, searching, tabs, order, layout and the window. What is typed finds one
("zip", "view gal"), the arrows choose and Enter does it; Escape closes the list. What does not fit what is chosen now is there, grey.

![The list of actions](../../assets/screenshots/minos-actions.png)

**Go to folder:** Ctrl+K lists the folders one was in, the latest first, and the favorites. What is typed finds these and every other
folder in the home folder, with letters left out ("nrwy" for Norway) or with the way to it ("doc/tri" for Documents/Trips). Enter
opens it, Ctrl+Enter in a new tab; an address that begins with / or ~ is opened as it is. Hidden folders are found while Minos shows
hidden items; network and cloud drives are not searched. It works in the open and save dialogs, too. The last 200 folders are kept in
`visited.json` beside Minos's state; "Remember visited folders" in Minos's settings leaves that out and forgets them. Code:
`src/palette.rs` (both windows), `src/finding.rs` (what fits), `src/visited.rs`. Tests: `cargo test palette` in packages/minos.

![Go to folder](../../assets/screenshots/minos-go-to-folder.png)

**A large look:** Space shows the chosen file over the window, as does "Quick look" in the right-click menu: a picture, the start
of a text, the first page of a PDF, a frame of a video, the cover of a song, what is in a folder or an archive. It is what the preview
pane can show, with a picture read at up to 2560 pixels. The arrows go on to the next file; with several chosen they go through those.
PageUp and PageDown scroll a text, Enter opens the file, and Space, Escape or a click beside it closes the look. While a name is being
typed to find a file, Space belongs to the name. Nothing is run or changed, and a file that is only in Proton Drive is not downloaded
for it. Code: `src/look.rs`, `src/preview.rs`. Tests: `cargo test look_tests` in packages/minos.

**A folder's own view:** the layout menu's "Custom view" lets the open folder keep its layout (details or gallery), order and grouping;
they are changed for this folder only from then on, and it opens with them, also after a restart. "Include subfolders" shows
those the same way, unless one has a view of its own; in such a folder the menu names the one above it, and a change there is a change
for all of them. Without the tick a folder is shown the usual way again. It goes with a folder that is renamed or moved in Minos, and
it is kept in Minos's own state, never in the folder. Columns and the thumbnail size are the same everywhere. Code:
`src/folder_views.rs` (the rule), `src/views.rs` (the menu). Tests: `cargo test view` in packages/minos.

**Tags** are colored names on files and folders, as many as wanted on each. Right-click > Tags lists them with a tick at those the
file has (at those all of them have, when several are chosen); a click puts one on or takes it off, and "New tag…" makes one with
a name and a color of its own. Typed in that menu, "tags red" and Enter is enough. The dots of a file's tags stand after its name,
or in the corner of its thumbnail, and the pointer on them says the names. Tags that files were seen to have are in the left pane:
a click finds every file with that tag in the home folder, files let go on it get it, and a right-click changes its name or color,
on all those files, or deletes it (the files stay). One that no file has any more leaves the pane when its search finds nothing.
In the search box `tag:Red` or `tag:"To do"` finds a tag, also with a part of the name behind it (`tag:Red plan`).
A tag is on the file itself (the `user.xdg.tags` attribute, which other file managers and Notes read too), so it stays when another
program renames the file, and copies and moves in Minos take it along. A drive that cannot hold attributes (a FAT or exFAT stick)
gets its files' tags remembered on this computer; Properties says so. The tags Minos kept for itself before go onto their files by
themselves, once. Code: `src/tagged.rs` (the files), `src/tagging.rs` (the window). Tests: `cargo test tag` in packages/minos.

**Trash and Settings** are at the bottom of the left pane, below a line, and stay there while the places above them scroll. A click
on Trash (Recycle Bin in the Windows layout) opens it, a middle click opens it in a new tab, files let go on it are deleted as with
the Delete key, and a right-click offers to empty it while it holds something. Its picture shows whether it does, also when another
program changed it. Settings are Minos's own. Code: `src/foot.rs`. Tests: `cargo test foot_tests` in packages/minos.

**A picture in the clipboard** (a screenshot, "Copy image" in the browser) becomes a file with Ctrl+V: a PNG in the open folder, named
after the time ("Picture 2026-12-29 22.15.png"), and its name can be typed at once. Text in the clipboard is not made
into a file. Ctrl+Z puts the picture in the Trash. Code: `fileops::new_picture`.

**Apps using it** (right-click a file, a folder or a drive in the left pane) lists the programs that have it, or something in it,
open, work in it or run from it. Show brings a program's window to the front, to save and close there; End asks once more and then
ends the program: it gets three seconds to finish what it writes, then it is ended by force. The list follows by itself while it is open. When a drive
is to be ejected and something still uses it, the list opens on its own, with Eject again. Parts of the desktop, and Minos itself,
are listed without End. Programs of the system and of other accounts are not in it, since Linux does not show what those have open;
one's own that cannot be looked into are named below the list.

**The drawer** collects files from different folders. Ctrl+D, "Add to drawer" in the right-click menu, or letting files go on it
puts them there; while files are dragged and it is empty, a field at the bottom of the window shows where. It holds where the files
are, not copies of them, and nothing moves for it. Browse on, then "Move here" or "Copy here" brings all of it into the open folder,
in one step for Ctrl+Z. One item, or all of them by the word "Drawer", can also be dragged out to a folder. What was moved leaves the
drawer, what was copied stays in it. A click on an item opens the folder it is in, its x takes it out, "Empty" takes out all; the
files stay as they are. An item renamed or moved in this window is followed; one that is not there any more is crossed out and left
behind. Each window has its own drawer, for as long as it is open; empty, it is not on the screen. Code: `src/drawer.rs`. Tests:
`cargo test drawer` in packages/minos.

**A note takes its pictures and its drawing along** when it is moved or copied to another folder: for `Name.md` the folder
`Name.assets` and the drawing `Name.mtzy` or `Name.md.mtzy` beside it, for `Name.txt` the drawing (Saga's file names, its
docs/MTZY.md). They count as part of the same transfer, also for Ctrl+Z. When another note there has the same name before its ending
(`Name.txt` beside `Name.md`) and stays, a move leaves with it what both may use.

**A note with a new name keeps its drawing:** renamed, `Name.md` with `Name.mtzy` becomes `New.md` with `New.md.mtzy`, and Ctrl+Z gives
both their old names. A copy into the same folder, and one that "Keep both" gives another name, has a drawing of its own, called like
it. The folder with the pictures keeps its name, since the links in the text name it, so the pictures show in the copy too. When a
note that was renamed goes to another folder later, the pictures go with it: Minos reads the links to a `.assets` folder beside the
note. A move leaves that folder where it is when a note that stays is called like it or leads there too. A drawing that may be another note's (the same two names) stays. Code:
`src/notes.rs`. Tests: `cargo test note` in packages/minos.

**Undo:** Ctrl+Z takes back what was done last: moving, copying, renaming, a new file or folder, unpacking, deleting to the Trash and
restoring from it. What was moved goes back to its place, what was copied or made goes to the Trash. The same two entries, with what
they are about, are in the Menu and in the right-click menu of an empty place in the list. Menu > Recent changes lists the last 50 and
has buttons for Undo, Redo and Forget. All Minos windows share the list; it is empty again after signing out, and is never written to a
disk. Changes are taken back one after the other, the last one first, and something new ends what could be done again.
- Nothing is replaced on the way back: when something else has the place by now, Minos asks (Skip, Keep both, Replace). A file that
  was replaced when the change was made is gone: the question says so beforehand, and Undo says it again.
- What was deleted for good cannot be undone; the list says so. A change on a drive that is not connected waits until it is.
- After a change of more than 50,000 files and folders at once, the list says that it cannot be undone. A folder counts as one.

**The top of the window** (laid out like the Files app's): the tabs in the title strip (+ for a new tab); under them the
navigation row: back, forward, up, refresh, the address bar (click it to type a path: Enter goes there, Esc cancels), the
favorite star, the sidebar button (folds the sidebar away; also Menu > Sidebar) and search. Over the list, the command bar: New
(a menu: Folder, File), Cut, Copy, Paste, Rename, Share, Delete and Properties on the left; Filter (only names with the letters
typed are shown, until you leave the folder; Esc clears it), Sort (name, date modified, size; up or down), Group (by type, date
modified or size, as Windows groups them: Today, Yesterday, Earlier this week ...; or none), the layout (details or gallery) and
the preview pane on the right. A button that does not apply is greyed (Paste with nothing to paste, Rename with nothing
selected, everything that changes files in This PC or inside an archive); every button's tooltip names its shortcut.
Share is greyed: the system has no file sharing service. In the trash folder the New button is not there: **Empty Trash**
(**Empty Recycle Bin** in the Windows-style layout) stands in its place while the trash holds something, and so does the same
entry in the right-click menu of the empty area of the list (nothing is made or pasted in the trash). It asks once ("Delete
the N items in the Trash permanently? This can't be undone", Cancel chosen first), then deletes the items that were in the trash when it asked
(the N in the question; something trashed while it asks stays, also when it has the name of one that another window put back
meanwhile) and their records (`Trash/files`, `Trash/info`) in the
background; an item that cannot be deleted is named in the status line and the rest still goes. A record left without its item
is removed too, once it is older than a minute (the record of an item being trashed at that moment is written before the item
arrives, so a younger one is left alone); names that are not UTF-8 find their record byte for byte. `minos
trash: --empty-trash` (the dock's Empty Trash) shows only a small pop-up with that question and **Delete permanently** / **Cancel** (Cancel
chosen first), loads no file window, and on Delete permanently deletes the counted items with the same code. When that takes longer than two
seconds, the pop-up says which item it is at and how many files and folders are gone so far. A trash that is not used at all (its
folder is a link, or is not yours) is not called empty: the pop-up says why nothing can be deleted. When something could not be
deleted, the pop-up stays open, names each item with the reason, and **OK** closes it. In the trash, **Delete** (the key, the
trash button on the bar and the right-click entry) deletes the selected items for good after one ask in the same style (Cancel
chosen first; "Delete N items permanently? This can't be undone", and one item is named), removing each item and its record (what has
its name by then and is not what I was asked about stays, and the status line says so). **A folder that is deleted for good goes with
everything in it, also what came into it while the question was open**; links are removed as links, never followed, and a `files` or `info` folder that is itself a link is refused. A read-only item (a folder without the write bit, or without read or search permission, that you own) is deleted too: the permission is given back to that folder first, only inside `Trash/files` and never through a link; a folder owned by someone else is named with its owner and left. **Restore** (a
button on the bar and an entry in the right-click menu, there only: elsewhere it is not shown) puts each selected item back
where its `Trash/info/<name>.trashinfo` says (`Path=`, percent-decoded; a relative one is against the top of the trash's own drive, as the
freedesktop trash specification has it), makes missing folders on the way and removes the record after each
success. The move never replaces anything (see "A new name never replaces a file" below); the conflict is named in the status line,
the item stays in the trash and the others carry on; any other failure is named the same way. When the place is on another filesystem than the trash, the item is
copied into a private hidden folder next to the place (`.minos-tmp-…`; files, folders with what is in them, links kept as
links, permissions and times kept), checked against the original, written to the disk (every file and folder synced), moved to
the place in one step that fails if the place is taken, the whole drive flushed (its name and every folder made for it are on it
then), and only then, when the copy is still there as it was made, removed from the trash with its record; if any step fails, only that copy is removed (read-only folders in it
too, and a copy that cannot be removed is named; what was changed in it or put into it meanwhile stays, and the line says so), the
trashed item stays whole, and whatever is at the place is never touched. Only one window restores an item: it locks the item's record
until it is done, and as long as that takes another window that is to restore, empty, delete or drag out the same item leaves it
alone and says so. Where a drive cannot lock files, only what goes back in one step is restored; what would have to be copied to
another drive stays in the trash, and the line says why. A
record is read up to 64 KiB, and one that cannot be a record is refused in a few words. If the item is back in its place but could
not be taken out of the trash, the status line says so and **Restore** once more finishes it: Minos sees that what is at the
place is the same, byte for byte, and only takes it out of the trash. A folder opened from the trash shows what was inside it: there **Delete** also deletes
for good after the same ask (never through the normal trash; a link on the way is not followed), Restore is not offered (those
items have no record of their own: restore the folder), and in the trash and in such a folder Cut, Paste and Rename are not shown
in the bar or the right-click menu, and Ctrl+X, Ctrl+V and F2 do nothing (an item's record is found by its name, so with another
name it could not be put back). Files let go on the trash, or on a folder that is a link to it, go the way of Delete, each with
its record; with Ctrl held nothing is copied there and the status line says so. Nothing is unpacked, compressed or made there
either, as it would have no record: the menu in the trash does not offer it, and in a folder that is a link into a trash the
status line says why. What is dragged out of the trash into another
folder takes its record along. When the window is closed while something is restored, deleted, formatted or ejected, the window
goes at once and Minos ends once that is done. Code: `empty_trash`, `delete_from_trash` and `restore_from_trash` in
`src/fileops.rs`, `Jobs` in `src/main.rs`. In split view each pane has its own tabs, navigation row and command
bar, and a narrow pane puts Sort, Group, the layout and the preview pane in one menu. Where that is not enough, the
bar leaves out Share while no app can share, then the word New beside its sign, and then the commands on the left move sideways
under the pointer's wheel or a drag (the whole bar in a very narrow pane). The navigation row moves sideways too, so no button lies
on another and none is out of reach. The tabs of a narrow pane get smaller, down to the folder's sign and the start of its name.
Code: `src/topbar.rs`, the rules in `src/commandbar.rs`, Group by in `src/grouping.rs`.

**Deleting on another drive.** What lies on the drive of the home folder goes to the home trash (`~/.local/share/Trash`).
- **On a second drive that stays in the computer** it goes to a hidden trash at the top of that drive (`.Trash/<uid>` or
  `.Trash-<uid>`, as the freedesktop trash specification has it), so nothing is copied between drives. When such a trash holds
  something, a line at the top of the Trash says so, "Also on DATA: 12 items", with **Open**. It opens as "Trash on DATA", and
  Restore, Empty Trash and Delete work there as in the home trash, on that drive only; Empty Trash says which one it empties
  ("on DATA"), and what is in the others stays. I chose a line for each drive and not one list of everything, so that it is
  always clear which drive gets its room back and Empty never reaches further than what is on the screen.
- **On a stick, a card or another drive with an Eject button** there is no trash, as on Windows. Minos asks first: "STICK has no
  Trash. Delete N items permanently? This can't be undone" (one item is named), with Cancel chosen. A trash that such a drive
  already has, made by another file manager, gets its line too.
- **Where a trash cannot be used** (a full drive, a drive whose top folder is not yours, a btrfs subvolume of its own) Minos asks
  the same and names the reason. An administrator can give everybody a trash on such a drive with a folder `.Trash` at its top
  that everybody may write to, with the sticky bit.
- **A network or cloud folder** keeps a trash of its own at its top. It is looked at on a thread of its own, so one that does not
  answer holds nothing up.

A drive's trash is used only when it is safe: a real folder and never a link, yours, and one that nobody else may change (on a
drive that knows no rights, such as FAT, every folder looks the same, and that is accepted); `.Trash` only with the sticky bit.
Any other is left alone: not shown, not filled, not emptied. A record on a drive never leads off that drive.
The drives are looked at when the Trash comes on the screen and when something changed, with no timer. Code: `src/trash.rs` (where
a thing goes, and the texts), `src/drivetrash.rs` (the lines), `packages/trash`. Tests: `cargo test` in packages/trash, and
`cargo test trash` in packages/minos.

**Several names at once.** With more than one file or folder chosen, F2 (or Rename) opens a dialog instead of the name in the list.
One rule makes all the names: find and replace, small or capital letters, and the form of the name, where `<name>`, `<number>` and
`<date>` stand for the old name, a number that counts in the order of the list, and the day the file was last changed. The
extension stays unless its box is ticked. Every new name is shown beside the old one before anything is renamed, and one that
cannot be is marked with the reason (two would have it, something else has it, it is empty or too long, it has a / or \ in it);
until none is left, Rename does nothing. Names can change places among themselves ("1" to "2" and "2" to "1"): one of them gets a
free name for a moment. If another program takes one of the names meanwhile, that file keeps its old one and the line says so. One
Ctrl+Z takes all of them back; tags and folder colors follow. Code: `src/names.rs` (the rule and the renaming), `src/renames.rs`
(the dialog). Tests: `cargo test names` and `cargo test several_are_renamed` in packages/minos.

**A new name never replaces a file.** Rename, New folder, New file, Restore, a new archive and every "name (2)" take a name only
while it is free. A link that points nowhere counts as a file, and when the drive cannot say whether a name is free, nothing is
done. On disks, FAT and exFAT the kernel looks and renames in one step (`RENAME_NOREPLACE`). NFS, NTFS through ntfs-3g and rclone
have no such step, so there Minos looks and then renames. A name that the drive calls too long is said before an archive is
packed, not after. A change of capital letters only ("report" to "Report") works on FAT and exFAT too, in two steps.

**Two Minos windows take turns on a drive.** To look at a name and then act on it are two steps, and two windows could both look
first. So a window takes the drive's lock before it looks and keeps it until it has acted: for every new name, and before
something is replaced, taken back, or deleted because its copy is safe, and for what goes into the trash and out of it. The locks
are empty files in `$XDG_RUNTIME_DIR/minos-drives`, one for each drive, so they work on every kind of drive, and a drive that
hangs holds up only what goes to it. A lock is never kept while something is copied, written out or asked, only while a copy that
is to be taken back is compared with its original (see below). Nobody waits for one while holding another, so two windows cannot
block each other. A transfer that has waited for 2 seconds says "Waiting for another task on this drive…", and Cancel ends
the wait: what is in its place by then stays, and if it was not written out yet the list says so. When the others do not let go
for 60 seconds, nothing is done and the line says "the drive is busy with another task, in this window or another. Try again". A
transfer ends there, as it does after a flush that failed; it does not wait again for each file. A move within a drive is copied
only when the drive says that it cannot do it in one step; after any other error nothing is copied and the line says why. Without
a folder for what runs (a session without systemd) the locks are in `~/.cache/minos-drives-<uid>`, and in `/tmp` only when the home
folder cannot be written to: there another user could make the folder first. Where none can be made, Minos says so and changes
nothing. Settings takes the same locks when it moves old downloads to the trash. **Known limitations:** other
programs, other users, other computers and a Minos in a container do not know these locks. What one of them puts at a name between
the look and the rename, a fraction of a millisecond on a disk and longer on a slow drive, is replaced: by Replace on every drive,
by a new name only where the kernel has no such step. Code: `packages/trash/src/turn.rs`, `put_over` and `rename_no_replace` in
`src/fileops.rs`, `move_in` in `packages/trash/src/dir.rs`.

**Is it still the same file?** Before Minos replaces, takes back or deletes something for good, it looks whether that is still
what it made or asked about: by its length, its time and the time it was made. NTFS through ntfs-3g, rclone and most network
folders do not keep the last one, and there another file can have the rest (two "VERSION" files out of two archives). So there
Minos also reads a file of up to 64 KB when it asks, and once more right before it acts. In a cloud folder each of them has to be
fetched for that, so a question or a transfer reads for about a second in all, and goes by length and time for the rest: 200 small
files in the trash of a slow cloud folder kept the question waiting for 50 seconds before. A copy that it takes back there (after a
flush that failed) it compares with the original, whatever its size: only what has the same in it goes, anything else stays and the
line says so. For a big file that takes a while, and a second Cancel ends it: the copy stays then. The half copy of a transfer that
stopped, in a folder that a program keeps, such as rclone, it tells by its length and by 16 pieces of 1 MB all over it, so that
Cancel and closing the window are quick. A copy whose original is gone by then stays too. A folder is the same one as long as it has
the same number, whatever was put into it; not in rclone and other folders that a program keeps, where whatever has the name has
the number: there a folder that something came into while the question was open stays, and the line says so. **Known limitation:** on
such a drive a file of more than 64 KB, one that Minos may not read, or one that it had no time to read, that took the place of
another one of the same length and time while the question was open is replaced or deleted as if it were that one.

**What rclone does wrong and Minos cannot see.** With rclone 1.76.1 two moves within a cloud folder can go wrong after rclone said they
were done, and Minos then says "Done" too. A file that gets the name of a folder deleted just before is empty and never reaches the
cloud. And when a big file replaces one that was written a moment ago, now and then the old content is back shortly after.

**Copies and moves are safe before anything is deleted.** A program that writes a file only hands it to the kernel, which puts it
on the drive within the next half minute. A move to another drive therefore deletes an original only after the drive has said that
it has the copy and its name: for one file that file and its folder are flushed, for many files the whole file system once
(`syncfs`). Right before an original goes, Minos looks at its copy once more: when that is gone or changed, the original stays, and the list
says so. When the flush fails the originals stay, the copies of that round are removed again, and the list names each file with the
reason. A copy that somebody changed meanwhile is not removed, nor is anything that was put into a copied folder: it stays, and the
list says so.
- **What a copy replaces** goes no sooner than an original does. The new files are written beside the old ones under hidden names
  (`.minos-tmp-…`), one flush puts all of them on the drive, then each takes its place, and a second flush puts that on the
  drive too. 5,000 small files took four flushes when I tried it, not one each. When the first flush fails the old files are all
  still there. When the second fails the new ones are in their place, whole. The list says which it is. Replaced is
  only the file the question was about: when it changed since then, or another one has its name, it stays and the list says so. So
  of two windows that replace the same file one does, and the other says that the file changed meanwhile; each has hidden files of
  its own and leaves the other's alone. This needs room for the old and the new files of a round at the same time; when the
  drive is full, Minos finishes the round so far and tries that file once more.
- **A copy that waits for the drive has a time that is 10 seconds off**, and gets the one of its original after the first flush. The
  same size and time is how Minos knows a file that is already there, so a copy that was given up, or was on a stick that was pulled
  out, is asked about the next time and never taken for a good one. The second flush is the price of both: about 5 milliseconds
  for one small file on the disk I tried, more on a slow stick.
- **The panel with the transfers stays as you left it**: open, or only the line in the bottom bar, also the next time Minos starts.
- **To a stick, a card or another drive with an Eject button** a copy, a move or an extraction is done only when everything is
  written. The data is written out as it goes, about two seconds' worth at a time (4 to 64 MB), so the bar tells the truth; at
  the end the list says "Writing to the drive…". A stick may be pulled out once it says "All transfers finished".
- **To a disk that stays in the computer** a copy is done when it is made. Only a move, and a copy that replaces something, wait
  for the disk. **A folder that a program keeps** on such a disk (gocryptfs, mergerfs) counts as one too: a flush there reaches the
  program but not the disk below, so Minos then flushes the drives of the computer as well. When the top folder of one of them is
  closed to you and the program may be using it, Minos cannot ask that drive alone and has all of them write out (`sync`). That
  reports no errors, and it can wait for a network folder that does not answer: Cancel ends the wait, and the originals stay.
- **To a network folder** nothing is flushed, as that could wait for the network: the server has a file when closing it went
  well, and an error there (such as a full quota) counts as a failed copy. **To a cloud folder** (rclone) the copy to be sure of
  is the one in rclone's cache on this computer; the upload goes on after that. When the disk with that cache is full, the list says
  so, and the half copy is removed again.
- **Cancel** stops copying, and what is copied already is still written out, so no file is lost. Cancel again, or while it already
  waits for another job or for the drive to write, ends the wait: the originals of a move stay ("Copied, and the original is
  still there"), a copy says "Might not be written to the drive yet", and one that was still to replace a file is removed again
  ("Stopped"), with the old file untouched. Closing the window gives the drive up to 3 seconds and then does the same.
- The window never waits for a drive, and transfers behind the one that waits keep their turn.

An original that changed while it was copied stays, and the list says so. A drive with an Eject button is one that `lsblk` calls
removable, hot-plugged or connected by USB, unless the system is on it; the sidebar goes by the same rule. **Known limitations:**
a stick that says it has written everything is believed, and so is a program that keeps a folder; an encrypted folder on a stick
counts as a disk that stays, so a plain copy into it is not waited for; a copy to a network or cloud folder has the time of its
original at once; when Minos is killed or the power goes in the middle of a round, hidden `.minos-tmp-…` files can stay behind. The
name says which run of Minos made them, and the next time something is replaced, packed, unpacked or restored in that folder those of
runs that are over are removed. What another computer left in a network folder stays until that one does so there. Making an archive on a stick
is not waited for. Code: `src/flush.rs`, `src/hidden.rs`, `transfer` in `src/fileops.rs`, `src/transfers.rs`. Tests: `cargo test fileops`,
`cargo test transfers` and `cargo test flush` in packages/minos (a stand-in for the drive says what was flushed and when).

**The details list and the preview pane fit without scrolling sideways:** Date modified, Type and Size start just wide enough
for the folder's longest date, type and size (and their headings), and Name takes the rest of the pane. Dragging a column's edge
keeps that width for the session; a folder whose widest values differ starts fitted again. The preview pane opens at its
narrowest, measured from its text (the details' labels and a date on one line, so a larger text size widens it), and keeps the
width it is dragged to. The sidebar's width is kept the same way: both widths are saved with the rest of Minos's state
(`sidebar_width` and `preview_width` in `~/.config/minos/state.json`, written once a drag of the pane's edge ends) and come
back on the next start. Only a dragged width is saved: a pane that opens narrower in a narrow window leaves the remembered width
as it was. A saved width that is not a number (null, text), is outside the pane's limits (sidebar 140 to 480, preview from its
narrowest to 520) or would take more than 40% of the window falls back to the default (the sidebar's 230, the preview's
narrowest), and the rest of the file is read as usual; a file from before, without the value, does the same. Code:
`fitted_widths`, `preview_min` and `pane_dragged` in `src/main.rs`, `sidebar_width_for`, `preview_width_for` and `PaneDrag` in
`src/state.rs`.

**Properties** (Alt+Enter, the wrench, or right-click > Properties): name, type, size, where it is, when it was made and changed, its permissions in
letters and words, and its owner; with nothing selected, the folder's. A folder's size (and several items') is counted on a
thread by the status bar's walker (`src/foldersize.rs`); on a network or cloud drive it is not counted (it would fetch every file). Code: `src/props.rs`.

**Cloud storage** (the sidebar): only what has been added, and nothing at all (no heading, no Manage link) before that: Proton
Drive once it is signed in or added in Settings (or its folder holds a synced copy), and every cloud drive added in Settings >
Cloud storage (packages/clouddrives). Whether Proton Drive was added is read from Settings' list and rclone's config
file at start and when Settings changes something, never on the frame. A connected drive, or a sync app's folder that is there, opens on a click; a drive that is not connected is
gray and connects on a click or with right-click > Connect (and opens once it is up); right-click > Disconnect, and Manage cloud
drives opens the Settings page. A green dot is a connected drive, a red one an error (the tooltip says which). The list follows
Settings without a restart; whether a drive is connected is read from the mount table every few seconds on a thread. When Proton
Drive does not start on Connect, Minos says what kept it off: there is no connection, its files are in the way, or its service is
not installed. It asks for the sign-in again only when none of that is known to be the reason. In the gallery a picture of a cloud
drive is shown once all of it is on this computer. Until then it has the icon of its kind, since a small picture would have to
download the whole file. Once rclone has the `proton` remote, only its mount counts as Proton Drive: files that lie in `~/ProtonDrive` while it is off are on this
computer only, so the row still offers to connect and none of them has a cloud mark. Without that remote, files in the folder are
a copy that another program keeps, and the row opens it. Code: `src/cloudside.rs`, `proton_place` in `src/places.rs`.

**Files that are not in a cloud yet** have a line under their drive's row, "3 files not in Google Drive yet": saved while the drive
was off, set aside at its start, refused by the cloud, not uploaded yet when the drive went off, or on their way for more than
half a minute. When some of them failed the line has a red dot and says "3 files waiting, 1 failed", and the bottom bar has "1 upload
failed" where the transfers are. A click on either lists them.

**The list of them** has each file with its folder, its size, since when it waits, and how it stands. What failed comes first,
with the cause in words: no connection, no answer in time, no room left, the sign-in is not accepted any more, a half upload is in
the way, the file was changed while it was uploaded, and so on. What the drive says in other words is shown as it is, its first
300 characters. rclone's queue does not have the cause, so Minos takes it from rclone's list of the last hundred transfers
(`core/transferred`); of an older one it says that rclone no longer says why. The list asks the drive again every two
seconds or less often, and only while it is open.

- **Retry** and **Retry all** send it again now and not after rclone's pause, which grows to five minutes. An upload that stayed
  from rclone's last run, and a file that was set aside, go up only after the cloud was asked whether it has something newer:
  `minos-cloud resume-uploads` does that, and Retry ends its pause. When that program is not at work, nothing is changed and Minos
  says so. "Retry sync" in a file's menu does the same.
- **Stop uploading…** moves the waiting file to `~/Cloud/NAME (not uploaded)`, where removing a drive puts such files too (on
  another disk, to a folder of that name there). It asks first. Nothing is deleted or copied, and what the cloud has of the file
  stays as it is. It is there for a file that was set aside, and while the drive is off for one in rclone's cache, when all of it
  is on this computer and no other drive that may have the same files is on. While the drive is on, rclone has no way to let go of
  an upload: deleting the file in the drive would delete the cloud's copy too, and the waiting one may be the only one with your
  work in it. So the list says to disconnect the drive first.
- **Open folder** shows a file that was set aside or saved while the drive was off.

Code: `src/uploads.rs`, `src/waitlist.rs`.

What follows holds for every drive that rclone mounts: Proton Drive, whose unit comes with Minos (`proton-drive.service`), and the
drives that Settings adds, whose units get the same steps by a drop-in of Minos ([CONTRACTS.md](../CONTRACTS.md)). Where Proton
Drive is different, it says so.

**Files saved in a drive's folder while the drive is off.** It is an ordinary folder then, and rclone refuses to mount over one
that is not empty, so a single file saved there used to keep the drive off for good. Before rclone starts, the unit runs
`minos-cloud park-uploads`, which sets the whole folder aside with one rename: nothing is copied, however much is in it, and a
program that is writing a file there goes on writing that file. When the start fails, `minos-cloud put-back` puts everything back
where it was saved.

**Which folder is taken, and why a drive may stay off.** `~/ProtonDrive` is Proton Drive's own. For any other drive a person may
have chosen a folder that has files of theirs in it, and those are for no cloud. So a folder is taken only when it was empty under
this drive before, which every start notes, or when it is the usual `~/Cloud/NAME` and was made after the drive's unit. In every
other case nothing is touched and the drive stays off. The person reads why, once in a notification and then in the drive's row
and on its page in Settings:

- The folder is not empty, and nobody knows for whom its files are. That is so when the folder was deleted and made anew or came
  from another disk with the home folder, and always on a disk that does not keep when a folder was made (NTFS by ntfs-3g). The
  files have to be moved to another folder.
- It is also the folder of another drive, one of the two is inside the other, or another disk is mounted in it. (The disk is a
  reason in `~/ProtonDrive` too: its files would go into the cloud. Settings adds no drive on the folder of another one, nor on a
  folder that has something in it.)
- What waits cannot be set aside: the disk is full, or a permission is missing.

**A drive that was changed by hand** gets none of this: one whose unit has another command than Settings writes or a drop-in of
your own (`systemctl --user edit`), and one that is not in Settings' list. Nobody knows what such a unit mounts, and it may be
there to read only. It starts as it would without Minos, so files in its folder stay where they are and keep it off.

**A start with uploads waiting.** rclone's full cache keeps every upload that was not finished and goes on with it at the next
start, so the drive shows the last save from its first moment. But rclone would put it over whatever the cloud has by then. So
`park-uploads` first asks the cloud about each one: does it still have exactly the file that the save was made from (rclone's
record names it), and nothing for a new file? Then the upload stays with rclone. Every other one is set aside by a rename (the
data file is moved, the cache record dropped), and goes in beside what the cloud has.

- **Who asks.** An rclone of its own (`rclone rcd`), with a control connection in the runtime folder that only this account can
  open. It ends before the mount starts, so the account is never used by two at once. Four files are asked about at a time. When
  nothing waits, nobody asks. With Proton Drive it uses the saved session, as the mount does after it, and rclone writes a renewed
  one into its settings at once. By rclone's code such a sign-in is six short questions to Proton. A new file is one more. For a
  change of a file that the cloud has, rclone lets Proton list the folder it is in, which takes longer the more files are there.
- **A folder of that name.** Where the cloud has no such file, `park-uploads` also asks whether it has a folder there, for half a
  minute at the most. When another computer made one, the file is set aside and goes in beside it. Otherwise rclone would try to
  upload it at every start, and the drive could not show what is in the folder.
- **No answer.** Without a network, or when the sign-in fails or takes more than a minute, nothing is touched and the start fails,
  as rclone's own start would: systemd tries again after 30 seconds, three times in all. (With Proton Drive rclone drops the saved
  session when it finds no network, with or without this, and signs in with the password the next time.) The questions about the
  files may take a minute too. What the cloud has not told by then is set aside.
- **How long a start takes.** Proton Drive's unit gives each step ten minutes. The unit of any other drive has the minute and a
  half that systemd gives. There all questions end after 67 seconds, and only as many uploads stay with rclone as the mount can
  look up in 45 seconds at the pace in which the cloud answered; the others are set aside. So a cloud that stays silent holds up a
  start for a minute and a half at the most, and one that falls silent in the middle of it for three minutes. After three tries
  it is over. Settings can stop a start before that.
- **Many new files.** rclone looks up every upload in its cache, one after the other, before the drive is on. So only the newest
  50 new files stay with it. (All of them are asked about, in that minute: rclone's record does not tell a new file from one that
  a program saved by renaming it over the old one.) Changes of files that the cloud has stay however many they are, as far as
  there is time for them.
- **A file of which only parts are on this computer** stays while the cloud has the file with the other parts, which rclone
  fetches before it uploads it, and also when the cloud does not answer for it. (When another computer has replaced the file by
  then, the parts come from that one, and the cloud gets a mixture of the two.) Without those parts it cannot go in: it is set
  aside, and the notification says so.
- **When the drive stops in the very moment of a save**, or crashes, rclone's record is from before that save. Nothing says
  whether all of it was saved, so the file replaces nothing and goes in beside what is there.
- **Opened once.** rclone 1.76.1 shows a file that it kept from its last run with the old length once it is uploaded, a new one as
  empty, and a line added to it then cuts the file. When the file was opened once through the drive before its upload, that is
  right. `resume-uploads` does it as soon as the drive is on, for the uploads that stayed and no others, and after each upload it
  has the drive look again. The uploads wait for it: 5 seconds as always, and longer when the cloud answered slowly. A file that
  is saved in the drive waits as long then, until the next start. The small ones go up first, so that no letter waits behind the
  films.
- **Asked once more.** `resume-uploads` has rclone hold these uploads back, and lets them go a few at a time. Right before that it
  asks the cloud about each one again. When another computer has saved the file by then, that file is first copied to "name
  (conflict from ...).ext" in the cloud, and the upload goes up after the copy is known to be there. As long as the cloud gives no
  answer, or the copy does not arrive, the upload keeps waiting, and it is tried again after longer and longer pauses, five minutes
  at most. An upload that failed is asked about again before the next try, and so is one that has not begun a minute after it was
  let go, because other files are before it. What still waits when the drive goes off is asked about at the next start like any other.

**Where they wait.** Nothing is ever copied to be set aside, so what comes from another disk waits on that disk:

| | Proton Drive | any other drive |
| --- | --- | --- |
| in the home folder | `~/.local/share/minos/proton-waiting` | `~/.local/share/minos/cloud-waiting/NAME` |
| the drive's folder is on another disk | `.ProtonDrive waiting` beside it | `.waiting for NAME` beside it |
| rclone's cache is on another disk | `~/.cache/minos-proton-waiting` | `~/.cache/rclone/minos-cloud-waiting/NAME` |

Cleaning tools leave the first ones alone, and backups keep them. So does Clear data in Settings > Apps, which says so when
something waits there. The last ones are in `~/.cache`: a tool that empties that folder, or rclone's cache in it, takes them
along. The same goes for an upload that stays with rclone, as for every save in the drive: it is in `~/.cache/rclone` until the
cloud has it. An earlier version kept uploads to Proton Drive in `~/.cache/minos-parked-uploads`; the next start moves what is
there.

**When a drive is removed** in Settings, what waits for it is moved to `~/Cloud/NAME (not uploaded)`, so that it does not go
into the next drive that gets the name. This is a rename too: what is on another disk gets a folder of that name beside the
drive's folder, or in `~/.cache/rclone`. Settings says how many files these are and where they go. When a drive is added, the
same is done with what is left of an earlier one of its name. What rclone's cache still has of a removed drive is deleted after
that, but only copies of what the cloud has, those whose record says that nothing in them waits. They stay when a program has
one of them open.

**Two drives of which one is an alias into the other.** An alias stands for a folder of another remote, and rclone keeps its files
under that one's name. So both drives had theirs in the same place of rclone's cache, and rclone's manual says that two of it must
not run on the same files. An alias therefore has a cache of its own, `~/.cache/rclone/minos-cloud-caches/NAME`, and both can be on
together. To each other they are like two computers: what one saves the other shows once it has looked again, after five minutes at
the most. Every other drive keeps its files where they always were, under a name that no other drive has.

- **Uploads from before.** At the start of the alias `park-uploads` takes those that still wait in its old place along, each with
  its record. Nothing is copied: a file gets its second name before it loses the first one, so one of the two places has all of it
  even when the computer goes off in between, and the next start goes on. What cannot go along is set aside and goes into the cloud
  as such files do. What can do neither (the disk is full) stays, is counted under the drive's row, and is tried again at the next
  start. Before anything is taken, rclone is asked what the alias stands for. When you have pointed it at another folder since, or there
  is no answer, the uploads stay with the other drive.
- **When the other drive is on or starting,** its rclone may have these uploads at work. They are left to it: it sends them to the
  same place in the cloud. The same goes for a mount that you made by hand, and when systemd does not say what the other drive does.
- **When the alias is removed,** what waits in its own cache is moved out. What is in the other drive's place stays there and goes
  up with that one. Without another drive there it is moved out, too.
- **Not covered:** an alias whose unit you changed by hand still uses the old place. An rclone that you start yourself, in a terminal or
  by a unit of your own, is seen once it has mounted. Before that it looks up its waiting uploads, and an alias that starts in this time
  may take them along; they go into the cloud from there. And when you point an alias at another folder while uploads wait in its own
  cache, these stay there: they are neither sent nor counted until it stands for the old folder again.

**How they get into the drive.** Once the drive is on, `minos-cloud resume-uploads` sends what was set aside straight into the
cloud. It does not copy the files into the mounted folder: it asks the rclone that runs the mount, by its control connection
(`rclone-proton.sock` or `yggdrasil-cloud-NAME.sock` in `$XDG_RUNTIME_DIR`), so there is one sign-in and one program. Four files
go at a time, the big ones last. The mounted folder shows each one as soon as it is in the cloud; until then it shows what the
cloud has, the older version or nothing.

- **A file leaves the waiting place only once the cloud has it.** Minos asks the cloud afresh: it has to have exactly this file,
  and the mount must have nothing to upload to that name. No record of rclone's cache says whether something arrived. Right before
  the file is deleted here it is looked at once more: one that was saved again meanwhile, or that a program has open, stays and
  goes in again.
- **An upload replaces only the file it was made from**, by the size and time rclone's record had of it. When the cloud has
  another one by now, or the file was saved in the drive meanwhile or is open there for writing, it goes in beside it as "name
  (conflict from 2026-12-08 13.21).ext" (its own time, UTC). So does a file saved while the drive was off when the drive has a
  different one of that name. When the cloud has the same file already, nothing is added.
- **An error is no answer.** While the cloud says nothing, nothing is decided: the file waits and is asked for again.
- **Several waiting saves of one file** go in one after the other, the oldest first. One that was made from the save before it
  replaces that one, which is an earlier version of the file then. Where nothing says so, the last save keeps the name, and the
  older one goes in beside it. Which was last is told by when it was saved here, whatever date the file has.
- **These notes** are an extended attribute of the waiting file (`user.minos.waiting`). One counts only for the path it was
  written for. On a disk that keeps none, uploads replace nothing.
- **A file that does not go in does not stop the others.** After five failures in a row there is a pause of 30 seconds, then
  longer and longer ones, half an hour at most, for as long as the drive is on, and the next start tries again. When the drive
  goes off in the middle, the file keeps waiting. Proton shows an upload only when it is whole, so the old version stays until
  then. (A cloud that writes straight into the file, as WebDAV does, can keep half of it under that name; the file then goes in
  beside that one.)
- **Without the control connection** (an older unit, or an rclone that does not answer) nothing is touched and the files wait.
- **Notifications.** When it takes longer than 30 seconds, the first one says how many files are being uploaded and where they are
  kept until then. The last one says how many are in the drive, how many got "conflict" in the name, and how many could not go in
  yet, why and where they are. The same state is not told again at the next start. No file is called "in the drive" before the
  cloud has it.

While a file waits, its drive's row counts it. In Proton Drive's folder it also has the mark of one that is being uploaded.

**What a kind of cloud cannot prove, and what that costs.** What Proton Drive can is known: it has checksums and times, and it
keeps what it gets, so size and time are enough where it gives no checksum. For any other drive Minos asks rclone what its cloud
can.

- **No checksum** (a `crypt` remote; WebDAV, but for Nextcloud, ownCloud and Fastmail): rclone reads the file back from the cloud,
  and that is compared. This is one whole download for each file, and one more when the cloud already had a file of that name and
  length.
- **No times** (the same WebDAV): nothing says whether the cloud still has the file that was changed here. So nothing is replaced,
  and a change that was not uploaded when the drive went off goes in beside the old file, as a conflict copy.
- **A cloud that changes files** (SharePoint does that with Office files), or takes one and does not show it, never has the file
  that was sent. It is sent once and what is there stays, a notification says so, and your own copy waits here until you delete
  it. A cloud that shows a new file only after a while is asked again for three minutes before that is said. (What is saved in the
  drive while it is on goes up by rclone alone, and rclone sends it to such a cloud again and again.)
- **Capitals** (OneDrive, Dropbox, Box): "Notes.txt" and "notes.txt" are one file there, and so Minos takes them for one. A file
  goes in with the capitals that the cloud has. A copy, a move or a new name in such a drive also counts "Notes.txt" as there when
  it is asked for "notes.txt", so Minos asks before it replaces it, and what would go there out of the trash stays in the trash.
  In the drive's own trash the second of two such names gets a number ("notes.2.txt"), and it goes back under its own name. (Other
  programs do not know this.)
- **Documents of the cloud's own** (Google's) have no length. No file replaces them.
- **Names with control characters** (a Mac's folder icon ends in one): rclone writes a symbol for each of them, and the file is
  shown under that name. It uses the sign ‛ to quote such symbols, so a ‛ that quotes nothing is there twice.

**What it cannot tell.**

- rclone's record does not say what a save was made from when the file was new or was saved as most programs do, renamed over the
  old one. Then it replaces the file that the cloud has when that one's date is older than the save. So a file that somebody put
  there under the same name meanwhile, on another computer or by moving it inside the drive, is replaced when it has an older
  date. When its date is newer, because the clock of the other computer is ahead, the save goes in beside it.
- Dates are compared in whole seconds. In a cloud without checksums, a change that keeps the length and the date is not seen.
- The cloud is asked about an upload that stayed with rclone right before it is let go, and not after that. What another
  computer saves in such a file in those seconds (a minute at most until it begins), or while it goes up, is replaced, and nobody is
  told. A file that is saved in the drive while it is on goes up by rclone alone: the cloud is not asked about it at all.
- Proton keeps what was replaced among the earlier versions of the file. Another cloud may keep none.
- A program that has the old version open and saves later replaces the new one, as it would after a change on any other computer.
  A file deleted from the drive before its waiting change is in comes back.
- In the first tenth of a second after the drive is on, a waiting file can still be shown with its old length. A new file that a
  program keeps open while it is uploaded is shown right only when the drive has looked again, a few seconds after the upload, and
  so is every new file when Minos cannot reach the control connection.
- rclone 1.76.1 can bring the old text back when a file is opened in the very moment in which a program renames the new one over
  it, or gives it another name, whoever opens it. Minos opens each upload that stayed once, right after the drive is on. Without
  that, a line that a program adds after the upload would cut the file.
- When the computer loses power, or rclone is killed, while rclone writes its record of a file, the record can be cut off. rclone
  throws away what has none. A whole file is set aside before that and goes in beside what is there; one with parts missing cannot
  be told from a film that was only watched, and is lost.
- A usual folder `~/Cloud/NAME` that you delete and make anew with files of your own, before the drive has started once with this
  version, is taken for the drive's.

Code: `src/held.rs`, `src/drives.rs` (what is each drive's own) and `src/bin/minos-cloud.rs`, tested with a stand-in for rclone's
control connection (`tests/rclone`): `cargo test held`, `cargo test --test proton_folder`.

**Drafts Proton refuses.** An upload that was cut off leaves a draft on Proton, and the next upload of that file is refused ("a
draft exists") unless rclone's `protondrive` remote sets `replace_existing_draft = true`; without it the file waited in the
cache at every start. Minos's sign-in writes it into the `proton` remote, and the mount's unit runs
`minos-cloud proton-defaults` before rclone, which adds it to a `proton` remote made earlier that lacks it (a value already
there, an encrypted config or no remote are left alone; nothing from the file is printed). rclone reads that setting when it starts,
so Retry on such an upload helps only when this rclone has it or the draft is gone. Otherwise the drive has to be disconnected and connected again, and
the list says that. Code: `ensure_replace_draft_at` in
`src/cloud.rs`, tested with a made-up config.

**A drive that is slow to answer** (Proton Drive on a bad line, a network drive) does not hold up the window. Whether a path is on
one, also through a link, is read from the mount table without asking the drive. What only the drive can say or do (list a folder,
a file's size and dates, a new folder, a rename, the trash) runs on a thread: from a disk the answer is there at once, from a slow
drive it comes in later, and the tab, Properties or the bottom bar says so meanwhile. How full the mounted drives are is asked on a
thread as well. Code: `src/later.rs`, `ask_drive` in `src/main.rs`, `may_stall` in `src/places.rs`; tested with a drive that takes
five seconds for every answer (`src/slow_tests.rs`).

**A disk that a hibernated system has open** (YGG-560) is not opened. Such a system comes back with its disks as its memory knew
them, so what changes on them meanwhile damages it, and opening a disk changes it. Before Minos opens one, it asks the operating
system (`labyrinth-hibernated`, [CONTRACTS.md](../CONTRACTS.md); without that program nothing is asked), whatever opens it: a click,
Minos itself when a drive is plugged in, or the panel's "Drive connected" notification (`minos --open-disk /dev/sdb1`). That can take
some seconds. The status line says so, and the window goes on. When a system has it open, a pop-up says what to do: start that system
and shut it down, then open the disk. When it cannot be told, the pop-up gives the reason and asks; Cancel has the keyboard, Esc is
Cancel, and **Open anyway** opens it. That button counts once nothing was typed or clicked for 0.7 seconds, since the pop-up can come
while you do something else; a click on another disk ends the question. When a drive is plugged in, Minos asks nothing: it opens the
partitions that no hibernated system has open, and the status line says of the others that a click opens them, or why they stay
closed. Until that is done the drive is not ejected or formatted. A disk that is mounted already is shown where it is, and one that
was swapped for another while Minos asked is not opened. A partition that is a part of an LVM or a RAID, or without a file
system says so, without a question. A click on a drive that has more than one partition to open shows them.

**An encrypted drive** (YGG-580; LUKS and BitLocker, as udisks2 opens them) asks for its password when it is clicked or opened from the
"Drive connected" notification, and is asked for again when it was the wrong one; BitLocker's recovery key works too. When it is only
plugged in, Minos asks nothing and the status line says that a click opens it. The password goes to `udisksctl` through a pipe, is in no
command line and no file, and Minos overwrites it after (not the copies the window toolkit makes while it is typed). **Eject** locks the drive again before it is switched off, and one that was unlocked
and could not be opened is locked at once. A disk inside the computer needs an administrator, whether it is encrypted or not: the
system's password window comes then. Code: `src/unlock.rs` (the pop-up), `Device::unlock` and `Device::lock` in `src/devices.rs`; tests: `cargo test
disk_tests`.

**Known limitations:** some hibernated systems cannot be seen, and then Minos opens the disk without a question: Windows, hibernated
or shut down with its fast startup; a system on another disk that is encrypted, or in an LVM or a RAID, and not open; and any system
on another disk, when the disk to open is a drive that can be unplugged. A disk that a hibernated system had open without naming it
in its `/etc/fstab` cannot be told from one that is free. Labyrinth OS's docs/CONTRACTS.md has the whole list. Code:
`src/hibernated.rs` (the question), `Device` in `src/devices.rs`, `src/diskask.rs` (the pop-up), `open_part` and `open_by_itself` in
`src/main.rs`. Tests: `cargo test hibernated` and `cargo test disk_tests` (stand-ins for `pkexec`, `udisksctl` and `lsblk`;
`MINOS_HIBERNATED` names another program, `MINOS_SYS_BLOCK` another list of disks).

**Menu > Settings** (Minos's own settings, in a window over Minos): new windows
and tabs, Browsing (search subfolders, show hidden items, and Proton Drive's file marks once Proton Drive was added), the
transparent window and its opacity, and a button to Settings > Cloud storage. Each change is saved at once into the
desktop's settings file (read again first, so another program's changes stay) and every open Minos window follows within a
second. Code: `src/settings_win.rs`.

**New windows and tabs:** Menu > Settings sets the first window (Home or where you left off), a window opened while another is open (Home or that window's current folder) and a new tab (Home or the current tab's folder). Open windows list their folder in $XDG_RUNTIME_DIR/minos/.

**Right-click > Remove location sounds** (on one file with sound in it: an audio file, or a video with an audio track): Heimdall's
`heimdall-scrub` writes a copy beside it, "name (scrubbed).ext" ("name (scrubbed 2).ext" when that is taken; the original is never
changed or replaced), without the sounds that can place or date the recording (aircraft overhead, mains hum) and without the
file's hidden information (dates, places, the device). The picture of a video is copied untouched. A small window shows how far it
is, with Stop; then Done (Show opens the folder with the copy selected) or Failed with the reason, and the status line says the
same. A job that was stopped or failed leaves no copy behind; one that was finished just before Stop is kept, and the status line says
that it is saved. Whether a file has sound is read from its content, not its name: its first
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

**Right-click > Convert to** (on files that are all of one kind): each gets a copy in another format beside it, under the same name
with the new ending ("name (2)" when that is taken; nothing is replaced, and the original stays as it is). Nothing is sent
anywhere. What is offered goes by the names' endings and by the programs that are installed; without them the entry is not there.

| Kind | Can become | Program |
| --- | --- | --- |
| pictures (HEIC, AVIF, WebP, TIFF, SVG, ...) | JPEG, PNG; WebP with ffmpeg too | `yggdrasil-pictures --save-as` |
| moving GIFs | also MP4 | ffmpeg |
| sound | MP3, M4A, Opus, FLAC, WAV | ffmpeg |
| films | MP4, MKV, WebM, GIF (the first minute), MP3 (the sound only) | ffmpeg |
| letters (DOCX, DOC, ODT, RTF) | PDF, DOCX, ODT, plain text | LibreOffice |
| tables (XLSX, XLS, ODS, CSV) | PDF, XLSX, ODS, CSV (the first sheet) | LibreOffice |
| slides (PPTX, PPT, ODP) | PDF, PPTX, ODP | LibreOffice |

A film's picture and sound are taken over as they are where the new format can hold them, and only the rest is made anew. An HDR film
that is made anew gets the colors of an ordinary screen. A JPEG or PNG keeps the date, the camera and the place of a photo (Remove
hidden info takes them out). A picture with see-through parts gets white there as a JPEG. The files are one transfer in the list
that copies use, with Cancel, and Ctrl+Z takes the new ones away. ffmpeg and LibreOffice run in a box (bubblewrap) that has the one
file, a folder for the new one and the system's programs, but no network and nothing else of the home (LibreOffice also sees your
own fonts). Code: `src/convert.rs`, `Job::conversion` in `src/transfers.rs`, `convert_menu` in `src/main.rs`.

![Right-click > Convert to](../../assets/screenshots/minos-convert.png)

**Extracting an archive** (right-click > Extract here / Extract to a new folder): each archive is a transfer in the same list
the copies use (the bottom bar's line and bar, the panel above it): its name, the bytes unpacked of the total, the speed, the
time left and a Cancel button; it waits its turn behind other transfers. The new folder has the archive's name; when all that
comes out is one folder or one file, that goes beside the archive without a new folder. What is copied inside an open archive and
pasted elsewhere, or dragged out of it, is the same kind of transfer (always a copy; a file lands in the folder by itself, a
folder with the folders it is in). The total is the unpacked size in the archive's own listing (`7z l -slt`, read first; the bar
says "reading the archive" meanwhile). An archive with a password is refused before it starts ("This
archive needs a password, which isn't supported yet"). The bytes done are what has
come out so far: the worker thread measures the hidden folder the tool unpacks into (`.minos-tmp-…` inside the destination) about every
500 ms, less often when the tree is so big that measuring takes long (measuring never takes more than a fifth of the time), so the window
never walks it. When the listing cannot be read the total is unknown: the bar then only slides, and the line shows the bytes
so far and the time elapsed. A compressed tar (`.tar.gz`, `.tgz`, `.tar.xz`, `.tar.zst`, `.tar.bz2`, and a single compressed
file) always has an unknown total: 7-Zip lists it as the one `.tar` inside, with a size gzip keeps modulo 4 GiB. The work goes through Heimdall's file guard for ZIP, tar and the single-file compressions, else
7-Zip (see below), always into that hidden folder and then moved into place (a name that is taken gets "name (2)", and nothing is
replaced; a move that fails partway names what was already moved). Cancel kills the tool and everything it started (it runs as a process
group of its own), removes the hidden folder, and removes the new folder when Extract to a new folder made it and it is still
empty; so does any failure or refusal. Files that were in the destination are never touched. Quitting Minos stops a running
extraction or copy and waits up to 3 s for it, and for the drive; the tool is also started with `PR_SET_PDEATHSIG`, so a Minos that is
killed leaves no tool unpacking on, an archive that is being made is given up with it and removed (it has a hidden name until it is
whole, so two that are made at once never write into one file), and the hidden folders a killed Minos left are
removed the next time something is extracted into that folder (never those of a Minos that is at work on another computer). When it ends the status line says
"Extracted NAME" (or "Extracted to FOLDER"), "Stopped extracting NAME", "Not extracted: NAME" for a refusal (its reason is in
the pop-up below; the panel's line says only "Not extracted"), or the reason it failed, which is listed in the panel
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
it, so a program that is asked to save offers another place; the status line says "readme.txt is a read-only copy from a.zip.
To keep changes, save them as a new file". A file that unpacks to more than 256 MB is not opened from inside the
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
"Waiting for the drive to respond: PATH") with **Cancel**, which goes back to where you were and stops that 7-Zip. The listing of
the last archive is kept until its file changes, so going around in it does not run 7-Zip again. Whether `x.zip` is an archive or a
folder of that name is asked of the disk each time, so an archive that was gone and is there again opens, and a folder that takes
its name is a folder. Only a network or cloud drive is not asked by the window: there what its last listing found counts, and
before that the name. A made-up archive of 200,000
files was there after about a second; the window was held for 0.2 seconds, once, to draw it. Code: `Pending` and `list_folder` in
`src/main.rs`, `list_until` and `split` in `src/archive.rs`. Tests: `cargo test out_of_archive` (a stand-in for 7-Zip that takes
ten seconds, an archive of 50,000 files, and one that was gone for a while).

**When the file guard could not do the work** (YGG-515), that is a failure and not a refusal: no pop-up, and never "Heimdall
blocked it". It is a full disk or too little room on it, a folder that could not be made, a sandbox or a decompressor (xz, zstd,
bzip2) that could not start, or an archive that cannot be read (the guard's exit 2). The reason is in plain words, without
system error numbers or the hidden folder's name, and a want of room says what to do: "Heimdall's file guard couldn't extract
it: the disk is full. Free up some space on that disk, or extract it to one with more room". A Heimdall with HEI-102 marks these
answers itself (`kind` "write"); an older one calls them "other", like a damaged archive, and there Minos knows them by how
their reason begins (`OLDER_GUARD_FAILURES`). Code: `guard_extract` and `could_not_unpack` in `src/archive.rs`.

**Files not fully scanned** (YGG-515): the virus scanner has limits of its own, so a very large file is unpacked without all of
it having been checked. The bottom bar then says so once, in amber beside "All transfers finished": "1 file not fully scanned". A
click on it opens the panel, where each of those files is listed under its archive ("Extracted, but not fully scanned for
viruses"; the pointer on a line shows where the file is). It is a note: the files are there, nothing is held back, and it goes
when the list is cleared. A Heimdall with HEI-100 says `"scan": "partial"`, which also covers a file the scanner gave no answer
for among others it did; with an older one Minos goes by each file's own `clamav` "not-fully-scanned". When the scanner was not
there at all (every file "unavailable") nothing was scanned partly and nothing is said. Code: `not_fully_scanned` in
`src/archive.rs`, `Progress::unscanned`, `finish_extract` and `bar` in `src/transfers.rs`.

The tests of both, and of the refusals below, use what the older and the newer `heimdall-fileguard` really answered, kept in
`packages/minos/tests/fixtures/fileguard_answers.txt`.

**When Heimdall's file guard refuses an archive** (YGG-367), a pop-up in the middle of the window names the archive and the
reason in plain words, from the fields of the guard's `extract --json` document (`kind`, `limit`, `value`, `max`, `allowable`):
"This archive is over the 512 MB limit" (the guard's `value` is where it stopped counting, never shown as a size; when
Minos's own listing gives the total, and it is no compressed tar, "This archive extracts to 7.2 GB, which is over the 512 MB limit"),
"One file in this archive is over the 256 MB limit" (`file-size`), "This archive extracts to more than 100 times its own
size", "This archive has more than the 10000 files and folders allowed" (`entries`, for a tar and a ZIP alike). (What the
guard says in its own words keeps its MiB and GiB.) Only a refusal of `kind` "bomb" with a `limit` and `allowable` true has **Allow**
and **Don't allow**: Allow runs that one extraction again with `--allow-large` (or opens that one file, also over the 256 MB
for opening; the guard still checks every file, and refuses
again, with only OK, when the caps stop it; an archive already known to be over those caps, such as a ZIP of more than 100,000
entries, has only OK from the start); before that run Minos compares the listing's total with the free space on the
destination and says so instead of starting when it does not fit; it is never remembered, so the next archive, or this one
another time, asks again. A name that escapes, a trick, a file the checks refused or a damaged archive (`escape`, `trick`, `scan`, `other`) show only
the reason and **OK**. Esc is Don't allow or OK. Don't allow leaves nothing: the guard removes what it wrote and Minos its hidden
folder, and the status line says "Not extracted: NAME". Several refusals ask one after the other. Code: `Refusal`, `guard_extract`
and `ExtractSpec::allow_large` in `src/archive.rs` (the refusal also goes into `Progress::refused`), `Extracted::refusal` in
`src/transfers.rs`, the pop-up in `src/refused.rs`, `poll_refusals` in `src/main.rs`. Tests: `cargo test refus` in packages/minos
(`MINOS_FILEGUARD` stands in for the guard: a bomb refusal, Allow with `--allow-large`, Don't allow, an escape without Allow).

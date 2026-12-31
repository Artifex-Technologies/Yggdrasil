# yggdrasil-cleanup

What Settings > General > Storage > Free up space counts and removes. It has no window and reads nothing from the environment: the
caller says where the home folder and its caches are (`Places`) and how to tell what is installed and what runs (`Computer`).

```rust
let at = Places::new(&home, |name| std::env::var_os(name));
count(&at, &computer, &stop, &|told| ...);      // each kind with its items, one after the other
let done = clean(&at, &computer, &chosen, &stop); // what was freed, left out, and what stayed and why
```

| Kind | What it is | How it goes |
| --- | --- | --- |
| `Caches` | the cache folders of installed apps, one item for each app (`src/apps.rs`, which also names what of them stays) | deleted; not while the app runs |
| `Previews` | `~/.cache/thumbnails` | deleted |
| `Shaders` | Steam's and the graphics driver's shader caches | deleted; Steam's not while Steam runs, the driver's not while a game runs |
| `Trash` | each item in the trash | deleted, with its record |
| `Builds` | what a project's tools make again, unchanged for 7 days (`src/projects.rs`) | deleted; not while something is started from it or uses it |
| `Downloads` | what lies in Downloads and did not change for 90 days | moved to the trash |
| `Big` | files over 1 GB unchanged for 90 days, disc images and virtual machines' disks for 7 (`src/files.rs`) | moved to the trash; not while a program has it open |
| `Duplicates` | files from 1 MB up whose content is there twice, in the person's own folders (`src/files.rs`) | moved to the trash; not when the one that stays changed or is gone |

The system's part is in `src/system.rs`. Counting it runs as the person; removing it runs in the helper `cleanup-system`, installed as
`/usr/lib/yggdrasil/cleanup` and started through pkexec with a word for each kind (`cleanup old-packages logs`). It takes nothing
else, finds again by itself what goes, and prints how it went as JSON.

| Kind | Its word | What goes |
| --- | --- | --- |
| `OldPackages` | `old-packages` | `paccache --remove --keep 1`; not while pacman works (`db.lck`) |
| `Logs` | `logs` | closed files of the journal, last written more than 14 days ago. `journalctl --vacuum-time` goes by a file's first line, so it would also take one that began before that and ended yesterday |
| `Crashes` | `crash-reports` | `core.*` in `/var/lib/systemd/coredump` |
| `CurrentPackages` | `current-packages` | `paccache --remove --keep 0`: the old ones too |
| `RestorePoints` | `restore-points` | snapper's points that it would tidy away itself some day, but for the newest five, the newest five from before a change of the packages with what each was (for the boot menu), the one Undo the last update goes back to, one marked important, and the one that is running |

`map::count` counts a whole drive for Storage > Storage analyzer: every folder with its biggest things, and the kinds of files. It
only reads, follows no link, and enters no other drive (`src/map.rs`).

## What it holds against

- **Links and mounts.** Every folder is opened from the home folder's own handle down with `openat2`, which refuses a link and
  another drive anywhere on the way, and everything is removed by its name in a folder that is held open. A folder that is
  refused is named, with the reason. A folder outside the home folder is refused too, also when an XDG variable points there; one
  that names the home folder itself does not count.
- **A cache folder that is something else too.** Browsers give their cache and their profile the same folder name, one below
  `~/.cache` and one below `~/.config`, so a variable that points a little wrong would make a profile a cache. Two guards, each
  enough by itself:
  - By where it is: the cache folder does not count when it is, or has in it, the settings, data or state folder (as the variables
    name them and as they usually are), `~/.var/app`, or one of the person's own folders (those in `user-dirs.dirs` and the usual
    ones). The same goes for a Flatpak's own cache folder. Of the settings and the data folder only parts go that apps name after
    their own caches (`GPUCache`, `steamapps/shadercache`), and none when a variable puts that folder among a person's own files.
    Folders are compared by their paths and by what they are (the drive and the number on it of the folder and of each one above
    it), as a home folder can have two paths: `/home` is a link to `/var/home` on some systems (`src/way.rs`). Folders on network
    drives are not looked at for this, as one that does not answer would hold the count up.
  - `user-dirs.dirs` is read in the one form it has, byte for byte: `XDG_MUSIC_DIR="$HOME/Music"`, or a whole path in the quotes.
    When it is there and cannot be read, or has a line in another form (the shell would read `~/Music` or another variable too),
    it is not known where all of the person's own folders are: then `~/.cache` is the only cache folder that counts, settings and
    data folders count only in their usual places, and Downloads is not guessed. The reason is told, with the number of the line.
  - By what is in it: a folder with a file in it that only a browser's profile has (`Login Data`, `prefs.js` and the like), at its
    top or up to two folders deep, or with pip's, yay's or paru's settings at its top, is left alone. This is looked at again right
    before the folder is emptied.
- **What an app does not make again.** yay's `vcs.json`, the commit each `-git` package was built from, stays, as does the same
  list of a paru before 2.0 (`devel.json`). So does the history (`.git`) of yay's and paru's clones: it holds the person's own
  commits to a PKGBUILD, which yay merges into each update, and which paru makes itself when its `SaveChanges` is on. Both take
  the files of a clone out of it again. Spotify is not in the list at all: its sign-in is in its cache folder, and it is not known
  whether the songs downloaded for offline listening are there too.
- **A build folder that is more than that.** It lies beside the file that says how to make it (`Cargo.toml`) and has the tool's mark in
  it (`CACHEDIR.TAG`, `pyvenv.cfg`, `CMakeCache.txt`), or, for `node_modules`, a lock file beside it: an app that was only unpacked
  has none. One that something is started from stays. The app menu, sign-in, the desktop, `~/.local/bin`, `~/bin`, the person's
  services, Yggdrasil's settings and the shells' start files are read for that, by the name of the folder and by where each path in
  them leads, so another name of the same folder counts too. When one of them cannot be read, no build folder is offered.
- **Files of programs.** Hidden folders are not entered, nor one that says it is a cache (`CACHEDIR.TAG`), nor one with libraries in
  it (`.dll`, `.so`), a Wine folder, an Android SDK or Steam's `steamapps`. The person's own folders are, whatever lies in them. Of
  the hidden places only those of libvirt and GNOME Boxes are looked at, for virtual machines' disks. A qcow2 disk that another one is
  built on is not offered: without it the other is worth nothing.
- **Both of a pair.** Of files with the same content one is never offered as a duplicate. It has to be there as it was compared
  when the other goes, also when it was ticked in another list and has just gone.
- **Change while it runs.** Something gone meanwhile is passed over. An item of the trash that is another thing than the one that
  was counted stays; one that only changed goes. A download that is another one or that changed stays. Whether an app runs is
  looked at again right before its cache goes: by its scope, and by the names its processes go under (`npm install x` as one word,
  `pip3.13`, `python3 -m pip`).
- **What it may not read.** A cache, trash or Downloads folder that may not be read is left alone and named, and so is a cache with
  such a folder up to two folders deep: a profile could be in it. With one deeper in it, an app's size is "at least", and a
  download does not count as old. What could not be removed is told with the reason.
- **A full drive.** Emptying caches and the trash writes no file. Moving a download to the trash does, for its record, so downloads
  go last; one that finds no room stays where it is, and nothing of it is left in the trash.
- **Names.** They are handled byte for byte, whatever their encoding, and are shown without line breaks and without marks that turn
  the writing direction.

A download's age goes by the newest change of anything in it, of the content or of the file
itself: a file unpacked or copied today with an old date is not old.

A file with several names (hard links) gives its room back with the last of them. When all its names are in the trash, or all in
Downloads, but in several items, each of these is shown as "at least" its size, and all of them together as what they give back
(`sum`).

## Known limitations

- A log file that was copied back from a backup counts from the day of the copy, so it stays longer.
- The room of a restore point is not known before, and btrfs gives it back some minutes after it was deleted.
- On btrfs, room that a restore point still holds comes back only when the restore point goes, so more can be shown as freed than
  the disk has free afterwards.
- When a program was last used cannot be known: a Python project's packages that are used daily without a change are listed too, unless
  the project runs while the page counts, or something from the list above starts it.
- A script elsewhere that starts a program in a build folder is not seen.
- Apps that are not in the list, and caches of apps that are no longer installed, are not counted.
- Only the home folder's own trash is looked at, not those of other drives, and a Downloads folder on another drive is left alone.
  From a Downloads folder that is a btrfs subvolume of its own nothing can be moved to the trash; the page says so.
- An app started with its profile more than two folders deep in its cache folder is not told from a cache.
- Of yay's and paru's clones only the history stays: a source file that was fetched by hand and put beside a PKGBUILD goes with the
  rest, and so does a change to a PKGBUILD that was not committed.
- A folder nested more than 400 levels deep is not deleted from the trash or from a cache, and neither are the folders it is in. It
  is named with that reason. The same goes for Minos, which empties the trash with the same code.
- A cache, settings, data or Downloads folder that a variable or `user-dirs.dirs` names by another path of the home folder than the
  one in `HOME` counts as outside the home folder, and is left alone.

## Tests

`cargo test` builds a made-up home folder and a made-up `/proc` in the temporary folder. There is no way for it to reach the real
home folder: the places are always given. Two tests need a drive that is full, and one a folder that is mounted twice: they run
again in a user namespace of their own with a small `tmpfs` as their temporary folder, and are left out where a user may not make
one. The test of the clones' history needs git, and is left out where there is none. The system's part is tested on a made-up
system with stand-ins for `paccache`, `pacman-conf` and `snapper`; the helper itself was tried in a container with a real journal and
the real `paccache`.

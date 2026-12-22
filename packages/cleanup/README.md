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
| `Downloads` | what lies in Downloads and did not change for 90 days | moved to the trash |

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
  - By what is in it: a folder with a file in it that only a browser's profile has (`Login Data`, `prefs.js` and the like), at its
    top or up to two folders deep, or with pip's, yay's or paru's settings at its top, is left alone. This is looked at again right
    before the folder is emptied.
- **What an app does not make again.** yay's `vcs.json`, the commit each `-git` package was built from, stays, as does the same
  list of a paru before 2.0 (`devel.json`), and in paru's clones their history (`.git`), which holds the person's own changes to a
  PKGBUILD when paru's `SaveChanges` is on.
- **Change while it runs.** Something gone meanwhile is passed over. An item of the trash that is another thing than the one that
  was counted stays, and so does a download that is another or that changed. Whether an app runs is looked at again right before its
  cache goes: by its scope, and by the names its processes go under (`npm install x` as one word, `pip3.13`, `python3 -m pip`).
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
Downloads, but in several items, each of these is shown as "at least" its size.

## Known limitations

- On btrfs, room that a restore point still holds comes back only when the restore point goes, so more can be shown as freed than
  the disk has free afterwards.
- Apps that are not in the list, and caches of apps that are no longer installed, are not counted.
- Only the home folder's own trash is looked at, not those of other drives, and a Downloads folder on another drive is left alone.
  From a Downloads folder that is a btrfs subvolume of its own nothing can be moved to the trash; the page says so.
- An app started with its profile more than two folders deep in its cache folder is not told from a cache.

## Tests

`cargo test` builds a made-up home folder and a made-up `/proc` in the temporary folder. There is no way for it to reach the real
home folder: the places are always given. Two tests need a drive that is full: they run again in a user namespace of their own
with a small `tmpfs` as their temporary folder, and are left out where a user may not make one.

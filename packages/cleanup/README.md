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
| `Caches` | the cache folders of installed apps, one item for each app (`src/apps.rs`) | deleted; not while the app runs |
| `Previews` | `~/.cache/thumbnails` | deleted |
| `Shaders` | Steam's and the graphics driver's shader caches | deleted; Steam's not while Steam runs, the driver's not while a game runs |
| `Trash` | each item in the trash | deleted, with its record |
| `Downloads` | what lies in Downloads and did not change for 90 days | moved to the trash |

## What it holds against

- **Links and mounts.** Every folder is opened from the home folder's own handle down with `openat2`, which refuses a link and
  another drive anywhere on the way, and everything is removed by its name in a folder that is held open. A folder that is
  refused is named, with the reason. A folder outside the home folder is refused too, also when an XDG variable points there; one
  that names the home folder itself does not count.
- **Change while it runs.** Something gone meanwhile is passed over. An item of the trash or of Downloads that is not what was
  counted any more stays. Whether an app runs is looked at again right before its cache goes.
- **What it may not read.** A cache, trash or Downloads folder that may not be read is left alone and named. With such a folder
  deeper in it, an app's size is "at least", and a download does not count as old. What could not be removed is told with the reason.
- **Names.** They are handled byte for byte, whatever their encoding, and are shown without line breaks and without marks that turn
  the writing direction.

A download's age goes by the newest change of anything in it, of the content or of the file
itself: a file unpacked or copied today with an old date is not old.

## Known limitations

- On btrfs, room that a restore point still holds comes back only when the restore point goes, so more can be shown as freed than
  the disk has free afterwards.
- Apps that are not in the list, and caches of apps that are no longer installed, are not counted.
- Only the home folder's own trash is looked at, not those of other drives, and a Downloads folder on another drive is left alone.

## Tests

`cargo test` builds a made-up home folder and a made-up `/proc` in the temporary folder. There is no way for it to reach the real
home folder: the places are always given.

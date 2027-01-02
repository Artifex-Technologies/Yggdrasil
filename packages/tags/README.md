# File tags (yggdrasil-tags)

Tags on files, shared by Yggdrasil's programs: a tag set in Notes is the same tag in every program that reads this crate,
and in other programs that read the freedesktop attribute. A library; it has no window of its own.

## Where a file's tags are

- **On the file**: its `user.xdg.tags` extended attribute, the names separated by commas with nothing between them
  (`Red,Work`), the freedesktop convention KDE's Dolphin and other file managers use too. `getfattr -n user.xdg.tags FILE`
  shows them and `setfattr` can set them; a tag set that way is read here the same as one set here (spaces around a name,
  empty names and repeats are ignored). A rename or a move on the same disk keeps the attribute; an ordinary copy (`cp`,
  Rust's `fs::copy`) does not, so a program that copies files calls `Tags::copy`.
- **On a disk without extended attributes** (FAT and exFAT memory sticks, some network and cloud mounts): in the fallback
  store below, by the file's full path with its links resolved. `Tags::location` says which of the two a file uses, for a
  Properties line. Only file names in UTF-8 can be kept there (FAT's always are).

## Names and colours

Seven colours, each a tag under its own name at first: Red, Orange, Yellow, Green, Blue, Purple, Gray (`Colour`, with the
red, green and blue of its dot, chosen to read on dark and light backgrounds). A colour's tag can be renamed; any number of
own tags can be added, with a colour or without; a name set on a file that is not known yet becomes an own tag without a
colour. Names are compared with letters in either case (`red` and `Red` are one tag, kept in the known spelling); a name is at
most 64 characters, without commas or control characters, and a file keeps at most 32 tags. Only names go on the files; the
colours are looked up in the known tags.

Renaming or deleting a tag changes the known tags, the fallback store, and the files the caller passes (the files it knows
to have the tag). A file not passed keeps the old name, which then shows as an own tag without a colour.

## The crate's own files

`~/.local/share/yggdrasil/tags` (`$XDG_DATA_HOME/yggdrasil/tags`), the folder mode 0700, each file 0600:

- `tags.json`: the known tags in their order, `{"version":1,"tags":[{"name":"Red","colour":"red"},{"name":"Work"}]}`.
  Missing: the seven colours under their own names (reading makes no file).
- `fallback.json`: `{"version":1,"files":{"/run/media/stick/plan.txt":["Red","Work"]}}`.
- `.lock`: every change takes it first (`flock`), so two programs tagging at once both land.

Each file is written whole to a temporary file beside it and renamed over it, so a reader never sees half of one. A file that
cannot be read as it should be is renamed to `NAME.broken` at the next change and a new one started.

## Moves, copies and saves

- `Tags::copy(from, to)` after a copy: `from`'s tags put on `to`, in whichever store `to`'s disk uses.
- `Tags::moved(from, to)` after a move or rename (a file or a folder, by a rename or by a copy and a removal): entries in the
  fallback store follow, those of a folder's files too; moved onto a disk with attributes, they go onto the files. Without a
  fallback store it does nothing and takes no lock.
- `Tags::forget(path)` after a delete: its entries (and those under a folder) leave the fallback store.
- `xattr::carry(from, to)`: every `user.` attribute copied, for a save that writes a new copy and renames it over the file
  (Notes' save). The system's own attributes (`security.`, `trusted.`) are not copied.

## API

| | |
| --- | --- |
| `Tags::open()`, `Tags::at(dir)`, `Tags::fallback_only(dir)` | the desktop's tags; tags whose files are in `dir`; the same with every disk treated as one without attributes |
| `get`, `set`, `add`, `remove`, `location` | a file's tags and where they are kept |
| `copy`, `moved`, `forget`, `fallback_files` | following files; every file in the fallback store |
| `registry`, `create`, `set_colour`, `rename`, `delete` | the known tags (`Registry::find`, `colour`, `with`: the known tags and other names in use, for a menu) |
| `parse`, `format`, `clean` | the attribute's value and a tag's name |
| `xattr::get`, `set`, `remove`, `list`, `carry`, `unsupported` | extended attributes through libc |

## How it is tested

`cargo test` in this folder, in folders under the system's temporary folder (tmpfs takes `user.` attributes since Linux 6.6;
where it does not, the attribute tests say so and pass, and the fallback tests run anyway):

- values split at commas, names cleaned, repeats in either case dropped, at most 32 tags;
- a tag set reads back from the attribute byte for byte as `Red,Work`, and as `getfattr --only-values -n user.xdg.tags`
  prints it where the attr tools are installed; a value written by another program is read the same way; add, remove, and no
  tags taking the attribute off;
- an ordinary copy loses the attribute and `copy` puts it back; a rename keeps it; `carry` copies every `user.` attribute;
- the fallback store (forced with `fallback_only`, standing in for FAT and exFAT): set, add, remove, a file's move, a folder's
  move, a copy and a delete, the folder 0700 and its file 0600; a name that only starts like a folder's is not under it;
- tags in the fallback store moved onto a disk with attributes go onto the file;
- the seven colours by default, own tags, a colour changed, a colour's tag renamed (the files given and the fallback store
  follow, the colour stays, its place too), a rename into another tag, a delete;
- two threads, each with its own handle on the lock, adding 20 tags to one file at once, with the attribute and with the
  fallback store: all 20 land;
- broken files set aside as `.broken`, not lost; a missing file is not tagged.

## Known limitations

- The fallback store is tested by forcing it, not on a real FAT image: mounting one needs root.
- A file moved or copied by a program that does not use this crate (Minos and Notes do) loses its tags in the fallback store
  (they stay under the old path), and an ordinary copy loses the attribute.

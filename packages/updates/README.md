# yggdrasil-updates

What the package repositories can update, asked without root and without touching pacman's own databases (a private copy of
the sync databases refreshed with `fakeroot pacman -Sy --dbpath`, as checkupdates does). One checker for Agora's Updates and
Settings > General > Software Update, so both say the same.

The private database is kept between checks in `~/.cache/yggdrasil/updates/db` (on disk; `$XDG_CACHE_HOME` when set). A
system list comes in, with its time, where the private one is missing or was written before it (the system synced since);
one an earlier check fetched after it stays, so pacman downloads only the lists the mirrors changed since. Which was written
last is told by the lists' change times, not by their dates, so a system synced back to an older list (a lagging mirror, the
archive) is followed. Each list is written whole beside its place, flushed and renamed in, so a check killed during a copy
leaves the older list; a list the system's pacman renames in during the copy is copied again (one that keeps changing is not
kept, and the next check brings it in). Before that, what a killed check or pacman left in the sync folder goes (`.part` files and pacman's
`download-*` folders), and nothing else.

Each folder of the private database is opened once and held, and the check's own reads, writes and removals in it go
through the open folder, so a folder another program swaps for a link never leads them elsewhere; `yggdrasil` is shared
with the other apps and never replaced (when it is not a real folder, there is no private database). pacman itself is given
the database by its path. The private pacman.conf, which names the command pacman downloads with, is never in the cache:
each check writes its own in a new folder of the session's runtime folder (`$XDG_RUNTIME_DIR/yggdrasil-updates-PID-N`,
0700), gives pacman that path and removes the folder when it ends. So a program that can write the cache (a sandboxed app
given it too) can make a check show wrong updates, or have pacman write a mirror's package lists into another folder by
swapping one while it runs, but never make a check run anything. Without `$XDG_RUNTIME_DIR` there is no private database.

One check runs at a time (the lock `~/.cache/yggdrasil/updates/lock`). A check that does not have the lock within two
minutes reads the private database as the other check has it and says so (`busy`). Every other way the private database
cannot be used (no runtime or cache folder, `yggdrasil` not a real folder, a write that fails, as on a full disk) has a
check read pacman's own databases, never a private copy left as it was. Both ask the download sizes, and both say the
refresh failed. See the doc comment in `src/lib.rs`.

`copy_list` (a package list copied with its time: pacman asks a mirror only for a list newer than its file) is shared with the
installer. It too writes the whole list beside its place, flushes it and renames it in, so a copy that fails partway (a full
disk) leaves the older list as it was.

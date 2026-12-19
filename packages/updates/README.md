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
the database by its path. One check runs at a time (the lock `~/.cache/yggdrasil/updates/lock`). Without the private
database, or when the lock is not had within two minutes, a check reads an earlier check's private database as it is, else
pacman's own, both with the download sizes, and says the refresh failed. See the doc comment in `src/lib.rs`.

`copy_list` (a package list copied with its time: pacman asks a mirror only for a list newer than its file) is shared with the
installer. It too writes the whole list beside its place, flushes it and renames it in, so a copy that fails partway (a full
disk) leaves the older list as it was.

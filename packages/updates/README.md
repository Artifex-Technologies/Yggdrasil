# yggdrasil-updates

What the package repositories can update, asked without root and without touching pacman's own databases (a private pacman
database refreshed with `fakeroot pacman -Sy --dbpath`, as checkupdates does). One checker for Agora's Updates and Settings >
General > Software Update, so both say the same. Beside the updates both ask which packages joined the operating system and are
not on this computer (`src/joined.rs`: the plain names its `joined` command prints, docs/INTEGRATIONS.md).

`pacman -Qu` knows only newer versions of the same name. A package that takes the place of an old one (`replaces` in its
repository's list; `pacman -Su` asks "Replace X with os/Y?") is named by `src/lists.rs`, which reads the lists the check has just
fetched (`bsdtar`, one thread for each list, beside `pacman -Qu`) and goes by pacman's own rules: the repositories in their
order, their `Usage`, `IgnorePkg` and `IgnoreGroup` for the old package and the new one, the version a `replaces` names. It
downloads nothing. I compared it with what the real `pacman -Su` said on made-up repositories by the hundred.

The same lists tell what is installed from outside the repositories (`Check::foreign`, and `foreign()` by the system's own lists),
as `pacman -Qm` does. When a repository has no list, that cannot be told: pacman would name every package installed from it, so the
answer is None. `Check::on` names the database the check read, for a program that is asked about the same lists.

The private database is kept between checks in the session's runtime folder, `$XDG_RUNTIME_DIR/yggdrasil-updates`. It is used
only when `$XDG_RUNTIME_DIR` is an absolute path to a real folder (not a link) that is the user's, with no group or other
permission bits (0700), and never by root (su or sudo -E can hand root a user's runtime folder); otherwise there is no private
database and pacman's own is read. The check asks no more of the folder than that. logind's runtime folder (`/run/user/UID`)
is also in memory and removed at logout, and a sandboxed app cannot reach it unless it is given that very folder; a session
that points `$XDG_RUNTIME_DIR` somewhere else gets what that folder gives. `yggdrasil-updates` holds the checks' `lock`, the
private `pacman.conf` (no signature checks and no `DownloadUser`, written whole by each check) and `db`: `db/local`, a link to
the installed packages, and `db/sync`, the package lists. A link or a file in the place of `yggdrasil-updates`, `db` or
`db/sync` is removed and the folder made; a folder of another user's is never used. A link in the place of the lock is removed;
a missing lock is only made, so two checks that start together never both run.

Each private list the system's own is up to date for is a link to the system's list (`/var/lib/pacman/sync/REPO.db`), so it
takes no memory. pacman asks a mirror only for a list newer than its file, which for a link is the system list's time, so a
check downloads only the lists the mirrors changed since the system synced; pacman writes such a list beside the link and
renames it over it, and the system's list is never written. Only those newer lists take memory, and the next check keeps them:
in logind's runtime folder a list a mirror serves stays in memory until a check after the system's next sync, or logout (pacman
downloads a list of 128 MiB at most). Before each check, under the lock, a system list is linked in where the private one is
missing, is neither a link to it nor a file, or is a file written before the system's list (the system synced since) or dated
over ten minutes after now. Which was written last is told by the change times, not by the lists' dates, so a system synced
back to an older list (a lagging mirror, the archive) is followed. Only a date to come counts: pacman asks the mirrors with a
list's date (the mirror's Last-Modified), so a mirror that answered once with a date to come (a bad one, or a man in the
middle) would otherwise have every later check hear "not modified" until the system synced. What a killed check or pacman
left goes (`.part` files and pacman's `download-*` folders in the sync folder, a `db.lck`), and nothing else.

One check runs at a time (the lock, which a check's pacman holds until it ends). A check that does not have the lock within two
minutes reads the private database as the other check has it and says so (`Asked::Busy`). Every other way the private
database cannot be used (no runtime folder of the user's alone, root, a list that cannot be linked in) has a check read pacman's
own databases.
Both ask the download sizes, and each says why the servers were not asked (`Asked::Busy`, `Asked::Not`). A refresh that fails
says whether a server did not give its list (`Asked::NoAnswer`) or something here failed (`Asked::Failed`). An
update line whose name or versions hold anything but what
package names and versions are made of (ASCII letters, digits and `@ . _ + - ~ :`) is dropped, so update text never carries
shell syntax, a path or an option. See the doc comment in `src/lib.rs`.

`copy_list` (a package list copied with its time: pacman asks a mirror only for a list newer than its file) is the installer's.
It writes the whole list beside its place, flushes it and renames it in (`write_whole`), so a copy that fails partway (a full
disk) leaves the older list as it was. Settings writes its kept answer the same way, never through a link left at its name; it
keeps it in `$XDG_STATE_HOME/yggdrasil` (`state_folder`, where Pause updates keeps its end too), not in the cache, which a
sandboxed app can be given, and reads its update lines back by the same rule as `pacman -Qu`'s (`plain_update`).

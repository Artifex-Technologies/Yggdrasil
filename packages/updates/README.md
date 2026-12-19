# yggdrasil-updates

What the package repositories can update, asked without root and without touching pacman's own databases (a private copy of
the sync databases refreshed with `fakeroot pacman -Sy --dbpath`, as checkupdates does). One checker for Agora's Updates and
Settings > General > Software Update, so both say the same. The private database is kept between checks in
`~/.cache/yggdrasil/updates/db` (on disk; `$XDG_CACHE_HOME` when set): the system's lists come in with their times only where
the private ones are missing or older, so pacman downloads only the lists the mirrors changed since the newest one at hand.
Each list is written whole beside its place and renamed in (a check killed during a copy leaves the older list), and a link
found in the folder is replaced, never followed. One check runs at a time (the lock `~/.cache/yggdrasil/updates/lock`); one that cannot have it within two minutes reads
pacman's own databases and says the refresh failed. See the doc comment in `src/lib.rs`.
`copy_list` (a package list copied with its time: pacman asks a mirror only for a list newer than its file) is shared with the
installer.

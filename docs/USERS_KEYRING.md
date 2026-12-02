# Users page and the keyring sync tool

Two pieces that keep the login password and gnome-keyring's login keyring together.

## Settings > Users (`packages/settings/src/users.rs`, `page_users` in main.rs)
- Shows who you are (name, login, administrator or standard, home folder) and the state of the keyring (unlocked / locked / not running).
- **Change password**: current, new, new again, a strength bar, the usual checks (8 or more characters, different from the current one, both new ones equal).
  It changes the password through the system's own `passwd`, run in a terminal of its own (`script -qefc passwd /dev/null`) and answered question by question.
  That is the point: `passwd` goes through PAM with the old and the new password, so `pam_gnome_keyring` (the `-password optional` line in
  `/etc/pam.d/passwd`) changes the keyring's password with it. KDE's Users page (gone with KDE) used AccountsService, which has no old password and would leave the keyring behind.
  Failures are put in plain words ("The current password is not right.", "The new password is too weak: ...", "do not match").
- Tested with a stand-in `passwd` (right answers, wrong current password, weak new password); the real `passwd` was never run by the tests.
- **Other accounts:** adding and removing them, the full name and the account type go through the account helper (`/usr/lib/yggdrasil/account`, packages/settings-helpers), with an administrator's password through pkexec.

## yggdrasil-keyring-sync (`packages/keyring-sync`)
- Runs at login (`/etc/xdg/autostart/yggdrasil-keyring-sync.desktop` in the profile) and does nothing unless the login keyring is locked.
- If it is locked (an administrator reset the password, or a tool changed it without PAM): a small window asks for the previous password and the current one.
  The current one is checked with PAM first, then the keyring's password is changed to it with gnome-keyring's `ChangeWithMasterPassword` (the call Seahorse uses)
  and the keyring is opened. "I don't remember it" starts a new, empty login keyring (after the current password is checked): the old file is moved aside as
  `login.keyring.old-<time>`, not deleted.
- `--check` prints the state; `--cli` (tests only) changes the password from `YGGDRASIL_KEYRING_OLD` / `YGGDRASIL_KEYRING_CURRENT`.
- Tested end to end against a private gnome-keyring (`tests/test_keyring_sync.sh`, run inside `dbus-run-session`): a keyring locked with an old password; a wrong
  previous password is refused; the right one changes it and an item stays intact; the new password opens it and the old one no longer does.
- The window itself was looked at on the real screen (against a private test keyring). The "start new keyring" path is written but not exercised.
- Both are built but not installed system-wide on this machine (release builds of the egui crates take minutes): `cargo build --release` in each folder, then install to `/usr/bin`.


## Other accounts (added 2026-10-16)

Settings > Users now lists the other accounts (uid 1000 and up, without the accounts the operating system keeps for itself) and can add one (full name, user name,
standard or administrator, password with strength meter), make one an administrator or standard, and remove one (home folder kept unless
you tick "also delete their files"). Each change asks for an administrator password (polkit action `org.yggdrasil.account.manage`, always
asks). The work is done by `/usr/lib/yggdrasil/account` (`packages/settings-helpers`, Rust, run with pkexec; its tests in `packages/settings-helpers/tests/account.rs`; the Python script it replaced was kept in `packages/settings/helpers/python/account` until 2026-11-15; git has it):
it validates names, puts the password on standard input only (never a command line), and refuses the account that asked, the accounts
listed in `/etc/yggdrasil/protected-accounts` (one per line, `name*` for a prefix; Labyrinth lists its assistant account there), logged-in accounts,
system users, and removing or demoting the last administrator. Not tested: a real run through pkexec (it needs your password). It ships
with the yggdrasil-settings package, with its polkit policy.
A new account's keyring is created at its first login, with its login password.

## Chromium and Electron apps use the keyring (YGG-201, 2026-12-01)
Chromium and every app that ships its own Electron (Anthropic's Claude app, Proton's Mail and Pass apps) choose where to keep
passwords and sign-ins by the desktop's name. They do not know "Yggdrasil", so they used plain files ("safeStorage not
available"). Vivaldi and VS Code were fine only because each has a flags file with `--password-store=gnome-libsecret`.
The session (`packages/session`, `own_session.rs`) now also sets `GNOME_DESKTOP_SESSION_ID=this-is-deprecated`, the value
gnome-session sets. These apps read that old GNOME variable as their last fallback and then use the Secret Service
(gnome-keyring), with no file per app.

What else reads it:
- **xdg-open** reads it too and opens with `gio open`, which uses the same default apps (mimeapps.list).
- **Qt** does not choose its theme by it in this session, because `QT_QPA_PLATFORMTHEME` is set.
- **Java** reads it for its desktop name.

The session's test checks the variable is set. Not yet seen on screen: the Claude app's log should say safeStorage is
available, and a sign-in should survive a restart.

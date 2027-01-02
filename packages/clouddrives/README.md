# Cloud drives (yggdrasil-clouddrives)

The cloud drives that Settings > Cloud storage adds, connects and removes, and that Minos lists under Cloud
storage in its sidebar. A library shared by both; it has no window of its own.

## What a drive is

Linux has no single cloud API, so a drive is one of two things:

- **An rclone remote mounted as a folder.** rclone signs in to the provider and `rclone mount NAME: FOLDER --vfs-cache-mode
  full --dir-cache-time 5m` shows its files as a folder (`~/Cloud/NAME` unless another one is chosen). The mount runs as a
  systemd *user* service, `~/.config/systemd/user/yggdrasil-cloud-NAME.service`, so it stays up when Minos and Settings are
  closed. That file is written only when Connect or "Connect at sign-in" is used for the first time, and removed with the drive.
  Proton Drive's remote `proton` is mounted by the service that ships with Minos (`proton-drive.service`, at `~/ProtonDrive`), so
  Minos's own Proton Drive sign-in and this list agree. rclone keeps the files of a mount in `~/.cache/rclone`, under the
  remote's name. A remote that is an alias of a folder in another one would have them among the files of that one, so Minos'
  step before the mount gives it a cache of its own; both can be on together
  ([docs/keys/minos.md](../../docs/keys/minos.md), "Two drives of which one is an alias into the other").
- **A folder a sync app keeps** (the Nextcloud or Proton Drive desktop app's folder): listed, never mounted.

## Signing in

The sign-in is always the provider's own, through rclone; no account of ours is involved.

| Provider | rclone type | How |
| --- | --- | --- |
| Google Drive, OneDrive, Dropbox, Box | `drive`, `onedrive`, `dropbox`, `box` | `rclone config create NAME TYPE`: the provider's page opens in the browser; Settings shows what rclone prints while it waits, and Cancel stops it |
| Proton Drive, WebDAV / Nextcloud, S3 | `protondrive`, `webdav`, `s3` | `rclone config create NAME TYPE --all` in a terminal: rclone asks for the user name, password, two-factor code or keys itself, so they never pass through Settings or a command line; Settings waits until the remote is there |
| An existing rclone remote | any | added to the list as it is |

A remote's name is 1 to 32 letters, digits, `-` and `_` (it also names the unit and the folder). A new one does not end
in `-`: rclone mounts none with such a name. Settings and Minos show `proton` as Proton Drive and `GoogleDrive` as Google
Drive (the names it gets with a 2 or 3 as Google Drive 2 and 3), every other drive by its name.

## The list

`~/.config/yggdrasil/cloud-drives.conf`, in the folder Minos already watches:

```
[remote GoogleDrive]
type = drive
mount = /home/me/Cloud/GoogleDrive

[folder Nextcloud]
path = /home/me/Nextcloud
```

Proton Drive is not in the file: Settings shows it whenever rclone has the `proton` remote, and Minos has its own row for it.
A section with a name or folder that is not allowed (a relative path, `..`, quotes, backslashes) is skipped when read.

## State

Connected (the folder, or what it leads to as a link, is in `/proc/self/mountinfo`), Connecting (the unit is starting),
Couldn't connect (the unit failed), Not signed in (a browser sign-in that was not finished: the remote has no token), Not connected;
a sync app's folder is Ready or Folder missing. Settings reads the mount table and one `systemctl --user show` every 3
seconds while its page is open and in front, and rclone's remotes when the page opens, after a change and while a
sign-in is awaited. Minos reads the mount table and the line that says why a drive stays off, on a thread every 3
seconds while it has a remote or Proton Drive to watch. Every 30 seconds, and when a drive comes or goes, it also counts
the files that are not in a drive yet, for which it asks the rclone of a mounted one what it still has to upload. It
draws again only when something changed, and starts rclone for the sidebar only to ask how full a mounted drive is,
every five minutes at most.

## Adding

A new remote gets a folder of its own: one that is empty or not there yet, and not the folder of another drive,
inside it or around it (links are followed). When files still wait for an earlier drive of that name, they are
moved out first, as they are when a drive is removed, and Settings says where they are.

## Removing

Remove first asks Minos what is not in the cloud yet (`minos-cloud not-in`), and the question says how many
files these are and where they go. Then it stops the unit, has Minos move those files out (`minos-cloud
move-out`: to `~/Cloud/NAME (not uploaded)`, or to a folder of that name on the disk they are on), disables the
unit, deletes the unit file (never Minos's Proton Drive unit), deletes the rclone remote (`rclone config delete
NAME`), removes the mount folder only if it is empty (`rmdir`), and takes the drive off the list. Files in the
cloud, and files in a sync app's folder, are never touched. A drive that is still mounted (a program has a file
open in it), or whose files cannot be moved out, is not removed; it says so. Of a drive whose unit was changed
by hand the files in its folder stay there. Without Minos nothing is asked and nothing moved.

What Minos does with files that wait, and which folder it takes them from:
[docs/keys/minos.md](../../docs/keys/minos.md), "Files that are not in a cloud yet".

## When rclone is missing

The Settings page says so and shows the install command (`sudo pacman -S rclone` on Arch-based systems); nothing is installed
for you. Sync app folders can still be added.

## Tests

`cargo test` here: the list read back as written and bad entries left out, `rclone config dump` and `rclone listremotes`
(short and long) parsed, the mount unit's text (quoting, systemd's `%` and `$`), the state from the mount table, the unit and
the token, `systemctl show` read per unit, and mount, "at sign-in" and remove run against a stand-in system in a temporary
home: they never start rclone or systemctl and never touch the real `~/.config`.

# App usage (labyrinth-appusage)

How long each app has been running and how much it sent and received, for Settings > Apps ("sort by usage", "sort by internet"). A user service, on for every person's account
(`labyrinth-appusage.service`; it skips system accounts such as the login screen's); it keeps app names, seconds and sums of bytes only, and
nothing leaves the computer.

The time goes into `~/.local/share/labyrinth/app-usage.json` as `seconds`, next to the launch counts labyrinth-launch writes
there (`launches`, `last`); every other key in the file is kept. Settings reads the file.

## How it works

Every app started by labyrinth-launch, by another launcher or by Flatpak runs in a systemd scope of its own
(`lapp_<id>_N.scope`, `app-<id>-PID.scope`, `app-<id>@HASH.scope`, `app-flatpak-<id>-N.scope`), and every scope is a folder in
this user's cgroup tree (`/sys/fs/cgroup/user.slice/user-UID.slice/user@UID.service/...`). The service follows that tree with
inotify: when a scope's folder is made it works out which desktop entry the scope belongs to, and when the app's last scope is
removed it writes the app's time down. In between it sleeps; while an app runs it also writes every five minutes, so Settings
sees time that is still being counted, and once more when the service is stopped (log out, shut down).

Each app counts once however many windows or scopes it has, from its first scope's start to its last one's end. Time while
the computer sleeps is not counted. Apps already running when the service starts count from then.

Without a cgroup v2 tree of the user's systemd it asks `systemctl --user list-units --type=scope --state=running` every 30
seconds instead.

Measured on my PC with three apps running: 0.6 MB (PSS), 156 KB of it its own.

## Bytes

The kernel does the counting: one nftables table (`inet yggdrasil_appbytes`) adds every packet's size to the app's folder in the
cgroup tree, TCP and UDP, so video streams count too. It holds nothing up and refuses nothing. What stays in the computer does not
count. With a VPN each byte counts once, at the app: the wrapped-up packets that WireGuard or IPsec in the kernel send are left out.

Only root may read such a table. So `yggdrasil-appbytes.socket` starts a helper for one question (`yggdrasil-appbytes`, an account
of its own with one right, CAP_NET_ADMIN), which makes the table when it is not there, answers with the apps of whoever asks, and
ends. Nothing stays in memory, and it writes nothing to the disk.

labyrinth-appusage asks when it writes the time down, works out what is new, and adds it to the app's `net` in the same file, by day:
`{"2026-12-31": [received, sent]}`. 30 days are kept. Without nftables or the helper everything else goes on as before.

It is written down when an app ends, every five minutes while one runs, once an hour otherwise (for apps that start with the desktop
as a service), and at sign-out. The kernel forgets a folder two hours after its last packet. Two limits: after `nft flush ruleset`
nothing is counted until the next question makes the table anew, and there is room for 4096 folders in two hours, for everybody on
the computer together; what comes after that is not counted.

The helper reads the numbers from the kernel itself (src/counters.rs). `nft list` looks through the whole cgroup tree for each
folder that is gone: with 100 of them it took 7.6 s.

## Commands

    labyrinth-appusage            run until stopped (the user service does)
    labyrinth-appusage --once     one sample: 30 seconds for every app with a running scope
                                  (asked of systemctl), then exit
    labyrinth-appusage --scopes   the scopes the service sees in the cgroup tree, each with its app

`LABYRINTH_APPUSAGE_FLUSH=SECONDS` changes the five minutes (the tests use it).

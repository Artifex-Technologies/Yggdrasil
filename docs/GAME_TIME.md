# Game time

I play games and run a local AI model on the same computer, and I want every bit of performance for them. So while a game
runs, background updates and chores wait and catch up afterwards. Security that watches keeps running: "leak watch and virus
scans should still work during a game. Definition updates can wait till after or before a game."

How it works, and what counts as a game (Steam's launcher, gamescope, Lutris, and names I add in
`/etc/yggdrasil/gametime.conf`): [packages/gametime](../packages/gametime/README.md). In short, systemd asks
`yggdrasil-gametime no-game` before each chore below starts. During a game the chore is skipped and noted, and a timer starts
it within 5 minutes of the game ending. Nothing stays running.

## What waits

| Chore | Manager | What it is | Why it can wait |
| --- | --- | --- | --- |
| `clamav-freshclam-once.service` | system | new virus definitions (every 2 hours; replaces the freshclam daemon) | the definitions from 2 hours ago still catch nearly everything; scanning itself keeps running |
| `heimdall-intel-update.service` | system | Heimdall's IP databases, threat lists and the security tracker | daily lists; a few hours late changes nothing |
| `heimdall-dns-blocklist.service` | system | the DNS block list (malware, phishing, scams) | the list in use keeps blocking; only the refresh waits. It also reloads NetworkManager's DNS, which I don't want mid-game |
| `heimdall-inventory.service` | system | the daily inventory of programs outside the packages | reads many files: disk and page cache a game wants |
| `limbo-image-verify.service` | system | Limbo's weekly full check of its base images (ships its own drop-in, used only when game time is installed) | reads every image in full: tens of GB of disk a game wants |
| `fstrim.service` | system | the weekly SSD trim | heavy disk work, can stall loading |
| `archlinux-keyring-wkd-sync.service` | system | the weekly refresh of the Arch packagers' keys | only matters at the next update |
| `snapper-cleanup.service` | system | deleting old restore points | btrfs deletions are heavy disk work |
| `yggdrasil-weather-record.service` | user | the hourly forecast recording | a late record is still a record |
| `yggdrasil-weather-nowcast.service` | user | the rain warning, every 10 minutes | no rain pop-ups over a game; it checks again right after |
| `boreas-watch.service` | user | Boreas' look at the northern lights, every 20 minutes (off until switched on) | no pop-ups over a game; it looks again right after |
| `labyrinth-publish.service` | user | building and publishing Labyrinth's packages | hours of compiling. Only its start waits: a build already running when a game starts keeps going (at nice 15 and idle disk priority) |
| `labyrinth-sarina-checkup.service` | user | Sarina's daily check-up | it would load the model onto the graphics card |
| the wallpaper slideshow | the panel | the next picture (every 5 minutes to once a day; [FYLGJA.md](FYLGJA.md), "Wallpaper") | it loads and scales a whole picture for a wallpaper the game covers. The panel looks through /proc itself (the same check, `yggdrasil-gametime`'s library) and tries again every 5 minutes |
| counting in Settings > Storage > Free up space | Settings | how much room caches, the trash, build folders, old downloads, big old files, duplicates and the system's old files take ([APPS_SETTINGS.md](APPS_SETTINGS.md)) | it reads the names and sizes of many files, and the content of those that may be there twice. Settings looks through /proc itself, with the same check, and goes on by itself within 5 seconds of the game's end |
| the look at how full the drives are | the panel | the free space of each drive, every 10 minutes ([NOTIFICATIONS.md](NOTIFICATIONS.md), "When a drive is nearly full") | no pop-up over a game and nothing read for it; the panel looks through /proc itself, as above, and 10 minutes later again |
| what an update left to do | the panel | the question about the restart, and the operating system's note ([NOTIFICATIONS.md](NOTIFICATIONS.md), "After an update") | no pop-up over a game; the restart itself can wait, and so can a repair. Only when there is something to say does the panel look through /proc, as above, and every 5 minutes again while it waits |

## On an untrusted Wi-Fi network

A computer that fetches its updates tells whoever runs the network which system it is, when it is on and what it lacks. So on a
Wi-Fi network that Heimdall calls untrusted (every one I have not said I trust), and while no VPN is up, the chores of the table
above that download wait as they do for a game: the virus definitions, Heimdall's lists and its DNS block list, the Arch
packagers' keys, and the building and publishing of packages. They start within 5 minutes of a better network or a VPN.

- **A day at most.** A laptop that only ever sees cafés and hotels still needs its virus definitions, so each chore runs once it
  has waited for a day, and then waits anew.
- **Any VPN counts**, not only Heimdall's: what matters is that internet traffic does not leave over that Wi-Fi network itself.
  A cable or a phone that carries the traffic counts the same way.
- **What never waits for this:** the weather, its warnings and Boreas (a storm on the way matters most when I am out), and
  whatever I start myself. A cloud drive in Files is something I use, not a chore, so it stays connected. Agora looks for
  updates only when I open it.
- **A wired network** is never a reason to wait: Heimdall calls each one untrusted until I make it home, and most are home.

`yggdrasil-gametime status` says "Updates are waiting: untrusted network, no VPN" while it is so. Settings > Wi-Fi & network >
a saved Wi-Fi network > Untrusted networks > "Wait for a VPN before updating" switches it off for all of them, with the
administrator's password (`network = run` in `/etc/yggdrasil/gametime.conf`, written by `yggdrasil-gametime network run`);
without Heimdall nothing waits for a network, and there is no switch.

## What leaves the graphics card

The assistant's models stay on the graphics card for some minutes after a question (Sarina's take 6 to 7 GB), and a game that
starts in that time would find a card that is mostly taken. So the panel tells the assistant to let go of it when a game's first
window appears, and again when a spoken question asked during the game is over. It looks through /proc at those moments only,
never on a timer. What it runs is `rest` in the assistant's integration file ([INTEGRATIONS.md](INTEGRATIONS.md)).

## What never waits

| Unit | Why |
| --- | --- |
| `yggdrasil-leakwatch` | the leak watch: a leak in a game or the desktop matters most during a long session |
| `labyrinth-scan`, `labyrinth-scan-watch`, `labyrinth-scan-full` | the virus scans: a file downloaded during a game is checked at once |
| `heimdall` (heimdalld) | the security watcher itself: alerts, detectors and responses never wait. Its own 6-hourly audits (packages, kernel, hardening) ask `yggdrasil-gametime status` first and wait like the chores (Heimdall `685c2dd`) |
| `heimdall-lan-scan` | who is on the home network; an intruder doesn't wait for my game to end |
| `labyrinth-sarina-held` | tells me when a program is broken because Heimdall holds its file |
| `yggdrasil-weather-warnings` | a tornado or a flash flood does not wait for my game to end; it asks one small question every 10 minutes |
| `yggdrasil-taskmanager-record` | the Task Manager's history, for whoever turned it on: one look a minute, and what was busy while a game stuttered is what one wants to see later |
| `snapper-timeline` | the hourly restore points: small, and the thing that saves me after a bad change |
| `sarina-night`, `labyrinth-sarina-reflect` | they already wait for games themselves |

## Virus definitions

ClamAV's `clamav-freshclam.service` is a daemon that keeps running and checks on its own clock, so it can't wait for a game.
Game time replaces it with ClamAV's own `clamav-freshclam-once.timer`, made to run every 2 hours (the daemon's default) with up
to 10 minutes of random delay, and its run waits during games. Installing or upgrading the package makes the switch; removing
the package puts the daemon back. ClamAV's settings in `/etc/clamav` are unchanged.

## Adding a chore

A drop-in `/etc/systemd/system/UNIT.d/gametime.conf` (or `/etc/systemd/user/…` for a user unit), then `systemctl daemon-reload`:

    [Service]
    ExecCondition=+/usr/bin/yggdrasil-gametime no-game %n

With `no-game --network %n` it waits on an untrusted network as well: for a chore that downloads by itself.

Only for a chore whose run can be late. Never for something that protects the computer while I play.

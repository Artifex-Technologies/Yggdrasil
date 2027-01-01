# Agora (`agora`)

An app store laid out like the macOS one: **Discover** (featured cards, then picks for Create, Work, Play and Develop), the four tabs, **Categories** (every sub-category with its count), **Updates**, search, and an app page with a Get / Open button, the source, review notes and what installing will run.

## The window
In a window under 760 points wide (a small one, or a larger one with large text: at 200 % a point is two pixels) there is no sidebar.
Its pages are tabs in the top strip then, level with the window buttons, and the search is below them. What has no room goes sideways
or on below, and nothing is cut short with dots: the tabs (the wheel, two fingers, a drag), the featured cards, the categories, an
app's buttons and the lists of packages go sideways (two fingers, a drag, Shift and the wheel), and names and descriptions go on in a
second line (up to eight lines, so that an app of an added source cannot fill the page). In a low window the sidebar scrolls. The
window opens as many times larger as the text, as far as the screen has room, and is never smaller than 560 x 380 points, unless the
screen is.

`every_page_fits_every_window` (`packages/market/src/sizes.rs`) lays out every page with made-up apps in six window sizes, with text from
100 to 250 % and in a font as wide as OpenDyslexic, and finds words or controls that overlap, are cut off or cannot be reached, by
mouse or by keyboard. A page or a dialog that is new belongs in its list (`places`). The tabs and the rows that go sideways are
`packages/yggdrasil-ui/src/sideways.rs`, which the Task Manager uses too.

## How installing works
No hidden installs: an app's page says what Get runs, `sudo pacman -S --needed ...` (the package repositories; Source on the page names the one, "Labyrinth OS repository" or "Arch repositories", by the package lists on this computer), `yay -S --needed ...` (the AUR: `yay` is the AUR helper installed on this system), `flatpak install -y flathub ...`, or the operating system's component command (its own components). Where it runs depends on whose app it is:

- **Reviewed apps** (the operating system's own catalog) are installed, reinstalled and removed inside Agora, and so is everything **Update all** does: with a progress card, the output under "Show details" and the desktop's own password box ("Install progress, reinstall" below).
- **Apps from repositories you added** open a terminal (Ghostty) that runs the command, for Get and for Remove, so the prompts and all output can be read there before saying yes; when the window closes the app's button changes to Open.

Passwords never pass through Agora.

## Sources
- **The operating system's catalog** (reviewed): the file named by `catalog` in its `packages` integration (see INTEGRATIONS.md; Labyrinth's is `/usr/share/labyrinth/agora/catalog.json` in its own repository), with apps in Create, Work, Play, Develop, Security, Internet and Utilities, each with a sub-category. Components can only appear in this catalog, and only when the integration names a `component` command. Without an integration Agora lists only the sources you add.
- **Repositories you add** (Sources, bottom of the sidebar): an https address to a catalog file, or the Omarchy plugin registry. Adding shows a warning and needs a tick: *(the system) hasn't tested or reviewed anything from this source. Its apps can do anything your account can do, so it's up to you to decide what to trust.* Their apps are marked "Not reviewed by" the system (an amber dot in lists, a notice on the page). A repository cannot mark itself reviewed, cannot define components, and package names that are not plain names are dropped (they end up in a shell command).
- **Omarchy plugins** (`omacom/omarchy-plugin-marketplace` registry.json, ~5,600 listings): browse and search only. They are QML for Omarchy's own shell and run unsandboxed there, so there is no install button; **View** opens the plugin's repository. Plugins tagged `games` show under Play. The plugins I wanted (timer, health, browser warm-up, agent usage, Proton Authenticator, controllers, 2048, Sudoku) were instead rewritten in Rust as native apps; they are in the system's catalog (Plugins, or Play for the games) and install like any reviewed app (THIRD_PARTY_NOTICES.md names each original).

## Look-alike names
A listing whose name imitates another is marked "Look-alike name" (amber, where the subtitle is) in every list, and its name is
drawn with hidden characters written out (`<U+200B>`). That is a name with letters from another alphabet ("Vivаldi" with a
Cyrillic а), fullwidth or mathematical letters, invisible or direction-changing characters (`yggdrasil-ui/src/lookalike.rs`, the
same check as Heimdall's and Labyrinth's), and an unreviewed listing that looks like an app of the system's reviewed list ("G1MP"
against "GIMP") or takes its very name from another source. Its page says why in plain words and what it really is: where it
installs from and the package or Flatpak id, the source it was listed by, and, once installed, the program its menu entry starts.
On while Settings > Security > Privacy > "Warn about look-alike names" is (`lookalike_warnings` in
`~/.config/heimdall/privacy.json`; read when the lists are built). Code: `src/names.rs`. Agora has no Flathub or AUR search of
its own, so the names it lists come from the catalogs only; those are the ones checked.

## Device software, offered by itself
Software for this computer's devices (Razer, Corsair, Logitech, gaming mice, printers, a laptop's fingerprint reader) is offered
without opening Agora: once the computer is online, when such a USB device is plugged in, and at sign-in, one notification names
what is missing, with **Install** (the component command, root steps through the password box) and **Don't ask again**. Closing it
means not now (asked again next session). Nothing installs without the click. The device list is the OS's (its `packages`
integration's `devices`, the installer's own list); see packages/device-offers/README.md.

## Writing a catalog file
```json
{ "name": "My apps",
  "apps": [
    { "id": "myapp", "name": "My App", "subtitle": "One line", "description": "A paragraph.",
      "category": "Work", "subcategory": "Office",
      "source": { "type": "pacman", "packages": ["myapp"] },
      "icon": "myapp", "tags": ["notes"], "launch": "myapp" } ] }
```
`source.type` is `pacman`, `aur` (packages) or `flatpak` (`app`). `category` is any text (Create, Work, Play and Develop get their own tabs).
A package or app name is letters, digits and `-_.+@`, and does not start with `-` (pacman, yay and flatpak would read it as
an option); an entry with any other name is left out. The same goes for `id` and `launch`: Open hands the launch (else the id)
to gtk-launch, and it names a `.desktop` file.

`publisher` (the operating system's catalog only) names who makes the app ("Proton AG"). An app's page says "from PUBLISHER" as a
link that lists everything of that publisher's in the catalogs, and a search for the name finds them. Without one the page names
the catalog the app is in, as before; a catalog someone added cannot name a publisher (it could claim another maker's name).

`caution` (the operating system's catalog only) is what someone should know before the app is installed, in a sentence or two:
that it reports how it is used, for example. The app's page shows it on an amber panel, and every first install asks with the same
words, wherever it was started: in a list, on the page or from a list of apps taken along. Installing again and updates do not ask.

`addon_of` (the operating system's catalog only) makes an entry an add-on of another one: `"addon_of": "krita"` names the
parent's `id`. In everything else it is an ordinary entry, with its own `source`, `editions`, `reviewed` and, when it has
something to start, `launch`. The parent has to be an entry of the same catalog that this edition lists and that is not an
add-on itself; an add-on whose parent is not there is never listed. How add-ons are shown: "Add-ons" below.

## Add-ons
An add-on is an optional package of an app: more brushes for a painting program, a set of tools for an assistant. It is
found on its app's page, not in the lists.

![An app's page with its add-ons: one installed, one with Open, one with Get (a made-up catalog)](../assets/screenshots/marketplace-addons.png)

- **Hidden until the app is installed.** An add-on is in no list while its parent is not installed: not on Discover or its
  featured cards, in the tabs, in Categories (it is not counted either), on a sub-category's or a publisher's page, in the
  search results, or under "Recommended with". With the parent installed it is listed like any app. One rule decides
  (`catalog::shown`), and every list is made from `catalog::listed`. I decided this because an add-on's package depends on
  its parent's: installed by itself it would bring the parent in without the parent's own set-up steps.
- **What "installed" means for the parent**: its own package. For an entry from the repositories or the AUR those are its
  packages. For a component it is the package built from the component's own recipe (`pkgbuild` in the components file),
  when it has one, not every package the component brings; a component without one counts when all of its packages are
  there.
- **On the app's page**: an **Add-ons** section before "Recommended with", one row per add-on of this edition, each with
  its own button. The section is not drawn while the app is not installed or has no add-ons.
- **On the add-on's page**: "Add-on for NAME" beside the publisher, a link to the app. Opened while the app is not
  installed (`AGORA_PAGE=detail:<id>`), the page says "Needs NAME", also a link, where Get would be, and nothing can be
  installed from it; the "Installs with: ..." line under Information is left out too.
- **Buttons**: an installed add-on has **Open** only when its entry names something to start (`launch`); otherwise the
  word "Installed". **Remove** is on its page. An update for an installed add-on is offered like any other, on the
  Updates page too.
- **Removing the app**: with add-ons installed, Remove asks first and names them. A yes removes them and the app in one
  job, the add-ons first. From the repositories that is one `pacman -Rs` call that names the add-ons' packages and then
  the app's, so all of it happens or none. A component is two steps: `pacman -Rs` for the add-ons' packages, then the
  component command's `remove ID`. A step that fails ends the job and the next one does not start. Each root step is a
  call the root helper already accepted (`pkg-root` with `pacman -Rs` and plain names): there is no new privileged
  command. For entries that are not reviewed the same commands run in the terminal, joined with `&&`. An add-on that is
  half installed is removed too (the packages of it that are there), and one marked `preinstalled` is left alone.
- **Why a component is two steps**: which of its packages go is the component command's to decide (it keeps those another
  part or the base system needs, and stops its services first), and that command takes no other packages along. pacman
  removes an app and its add-ons together only when one call names them all, so here it cannot.
- **A removal that stops part-way** says what is gone and what is not, by name, on the card and in the desktop's
  notification. When the app's own step fails, the card reads "Sarina and its add-ons were only partly removed", and under it
  "it stopped with an error (code 1). Tarot was removed; Sarina is still installed." Remove on the app's page then removes
  the app alone. A cancel after the first step starts no second one, or stops it, and says "Tarot was removed and stays
  removed. The removal of Sarina was stopped." (a cancelled install is taken back; a removal is not). Retry on a stalled job
  runs it again from the step it stopped at, so add-ons that are gone are not removed a second time.
- **Jobs of one family do not cross**: while an app is being removed, nothing is done to its add-ons (their button shows
  "..."), because an add-on installed then would bring the app's package back by dependency; and Remove is not on an
  app's page while one of its add-ons is being installed, updated or removed.
- **Added repositories cannot use the key**: their entry stays an ordinary, unreviewed one, so it can neither hide itself
  nor appear on another app's page, and an entry of theirs with a parent's `id` does not become the parent.

Tested in `packages/market/src/catalog.rs` on `packages/market/test-catalog.json` (hidden without its parent, listed with
it, hidden in another edition, never shown without a parent in this edition, search, the counts, a component's own
package, what the button offers, the removal order, which jobs wait for their family, an added repository) and in
`src/install.rs` (a job's steps run in order and stop at the first failure; a cancel starts no further step; a job run
again starts at the step it stopped at; a removal that failed or was cancelled part-way names what is gone and what is
not; the removal's first step passes `pkg-root`'s own check).

## Known limitations
Plugins from the Omarchy registry are not installed (see "Sources"). There are no ratings, and an app's page has no pin to the start menu. (Pin to dock is there for an installed app with a menu
entry; `yggdrasil_conf::dock`, which the panel re-reads within a second.)

## Earlier searches
The search field shows the last five searches while it is empty and in use, with a way to clear them. The last eight are kept in `~/.local/state/yggdrasil/agora-searches`, on this computer only.

## Descriptions and screenshots
An app's page can show a fuller description, screenshots, the licence, the maker and the website. The data is AppStream, the standard store metadata:
- **The app's own** (`appstreamcli dump`, from the installed app: no network). The ArtCraft apps ship good metadata with screenshots.
- **Flathub's public AppStream service** (`https://flathub.org/api/v2/appstream/<id>`) for the apps in the system's catalog that are on Flathub (`flathub` field). Cached in `~/.cache/yggdrasil/market/details`.
- Pictures are downloaded from where that data points (Flathub's media server, the app's repository) into `~/.cache/yggdrasil/market/img`, HTTPS only, 8 MB each.
- **Icons**: the vendor's own, from this computer, else Flathub's, else the address in the system catalog's `icon_url` (for apps on neither, such as the ArtCraft apps from the AUR: their repository's icon, pinned to a commit). That address is fetched once in the background, HTTPS only (redirects too), at most 1 MB, and kept in `~/.cache/yggdrasil/market/icons` under the app's id only if its content is a PNG (up to 1024 px a side) or an SVG that draws only itself (no scripts, pictures or links outside the file). Then the brand logo, the icon pack's, and the letter tile.

**Nothing is fetched until you say yes.** The first app page with remote data asks ("Allow screenshots and longer descriptions?"); the answer is kept in `~/.config/yggdrasil/market/settings.json` and can be changed under Sources. Added repositories cannot set these fields (they are read only from the system's own catalog), so a repository cannot make the Marketplace contact an address of its choosing.

## Install progress, reinstall
Installs, removals and updates of **reviewed** apps now run inside the Marketplace: the Get pill fills as it goes, the app's page shows a progress card (what it is doing, a bar, and "Show details" for the output), and **Activity** in the sidebar lists everything running or finished (the badge counts running ones). A desktop notification says when it is done. **Reinstall** (next to Remove, on an installed reviewed app) runs the install again without `--needed`.
- Commands: `pkexec pacman -S/-Rs --noconfirm` (repositories), `yay -S --noconfirm --sudo /usr/lib/agora/sudo` (AUR), `flatpak install --user` (Flathub), the integration's `component` command with `install`/`remove` (components, with `AGORA_SUDO=/usr/lib/agora/sudo`); "Update all" has steps of its own ([Updates](#updates)).
- On a system where a repository has no package list yet (fresh from an old image, or a repository was added since), pacman finds no package of it and yay would look for all of them in the AUR. An install or reinstall from the repositories or the AUR then begins with the full update of the repositories, in the same job, which fetches the lists; the lists alone would leave the system half updated. While that step runs the card has no Cancel. In a terminal the line begins with `sudo pacman -Syu`. Removing an app needs no lists.
- Administrator rights are asked for through the desktop's own password box (polkit); `/usr/lib/agora/sudo` is a stand-in for `sudo` that yay and the component command use. A dismissed box shows as "Cancelled".
- Apps from repositories you added are not run this way: they still open a terminal, so their prompts (an AUR build file, for instance) can be read before saying yes.
- One package operation runs at a time: another one started meanwhile shows "Waiting" and starts when the one before it ends (they share the package database's lock); one cancelled while it waits is dropped.
- pacman's lines under "Show details" are English, whatever the desktop's language: Agora reads the bar and the reason of a failure from them.
- When a hook of the operating system stops pacman before it changes anything (Labyrinth OS has three: a rollback that waits for the restart, a computer that is switching off, a `/boot` that is not mounted), the card says the last line that the hook printed, without its program's name.
- An AUR build says which package it is on: "Building libexample (1 of 2)", then "Packaging" and "Installing", from yay's `(n/m) Parsing SRCINFO` lines and makepkg's `==> Making package`. The bar follows the builds (each package a share of it), not pacman's installs of build dependencies in between, and makepkg's own steps (its source download, "Removing libtool files") keep the build's words. Tested on a recorded install (`packages/market/tests/fixtures/yay-aur-build.txt`).

## Cancel, history, smoother bar
- **Cancel** (on the progress card): the user-level programs (yay, makepkg, flatpak) are stopped through their process group; the administrator part runs inside `/usr/lib/agora/pkg-root` (started with pkexec, one password box), which watches a cancel file in `/run/user/<uid>/agora/` and, on cancel, stops pacman, removes the packages that run had added (the set of installed packages before and after) and the package files it downloaded. The Marketplace removes an AUR build's folders in `~/.cache/yay` and uninstalls a Flatpak it had just added. A cancelled install is not put in the history. `pkg-root` (packages/agora-helpers) accepts only `pacman` install and remove commands with a short list of options, plain package names, and a cancel file inside the invoking user's runtime folder (`packages/agora-helpers/tests/pkg_root.rs`).
- **History** (sidebar, above Sources): apps whose install (or reinstall) *finished*, newest first, with the date; Open or Get beside each one, "Clear history". Kept in `~/.local/share/yggdrasil/market/history.json`. Cancelled and failed installs, removals and updates are not added.
- **Bar:** downloading and installing are two stretches of one bar (each half, when there was a download; pacman's per-file download bars and its `(n/m)` install counts are read), it never goes backwards, it starts moving the moment the job begins, moves on gently while a build gives no numbers, and is eased toward each new value so it glides.

## Take your apps with you
**History > Take your apps with you** (YGG-720) saves the names of the installed apps in a small file. Agora on another computer opens
it, shows what it means there, and installs what is ticked.

- **What is in it:** the apps of the system's catalog that are installed, apps from Flathub, and every other package that someone
  asked for (`pacman -Qqe`), from the repositories or the AUR. What came in as a dependency is left out, and so is what the
  operating system names as its own (`base`, [INTEGRATIONS.md](INTEGRATIONS.md)). Packages without a menu entry (tools, drivers,
  headers) stand in a part of their own. It holds no settings, no files, and nothing about the computer or its owner.
- **Opening it** changes nothing. The page lists the apps, ticked; the other packages, not ticked, because some belong to the
  computer they were on; what is here already; and what is not available here, with the reason. It says how much there is to
  download: pacman's own sum with everything the packages need, and Flathub's sizes (without shared runtimes). The size of an AUR
  build is not known before. An add-on can be ticked only with its app, and is installed after it.
- **Install** does what it does anywhere in Agora: the system's reviewed apps and components are installed here with progress, one
  after the other. Everything else goes into one terminal window when they are done, where pacman, yay and Flatpak ask and yay shows
  its recipes. A package that moved from the AUR to the repositories is taken from the repositories.
- **The file is not trusted.** It can name packages, Flathub apps and the system's components, each by a plain name: an option, a
  path, an address or anything a shell would read refuses the whole file. The names written beside them for people are not read; the
  page shows the catalog's name or the package's. An added source cannot name a package after another app here either.
- **What is asked:** saving asks nobody. Opening a list asks the AUR about its AUR packages, and Flathub for its list of apps when the
  file names one of them. When they do not answer, nothing is called gone.

```json
{
  "agora_list": 1,
  "saved": "2026-12-30",
  "apps": [
    { "name": "Krita", "from": "repositories", "packages": ["krita"] },
    { "name": "org.example.App", "from": "flathub", "id": "org.example.App" },
    { "name": "Steam and Proton", "from": "system", "id": "gaming" }
  ],
  "other_packages": [{ "name": "example-bin", "from": "aur", "packages": ["example-bin"] }]
}
```

## When the desktop ends in the middle
pacman and a component's setup run in a service of the system (packages/agora-helpers/README.md, "The service"), so a crash of
the desktop, a sign-out or the end of Agora does not cut them off. The next Agora shows such a job in Activity and on the app's
page like any other: its output from the first line, the bar, Cancel where the job has it (a full update has none), and how it
ended. Nothing else starts beside it. A job that ended meanwhile is shown the same way, once. A finished install goes into the
history as always.

- **What had not begun is not begun by itself.** The card says what was not done, and **Retry** does it: "The update is finished, but
  Agora was closed before the apps from the AUR were updated", "the system was updated, but Agora was closed before Krita was
  installed", "Agora was closed before the rest was removed. Tarot was removed; Sarina is still installed." A job that was still
  waiting its turn is forgotten.
- **yay's builds and Flatpak end with the desktop.** They change nothing of the system. The card says "Installing Krita was
  interrupted" and "Agora was closed before it finished", with Retry. So it does when the password had not been given yet. When only
  Agora was killed, yay can build on for a while; the next Agora stops it first, so a Retry never runs beside it. An app from
  the AUR whose packages were all installed by then is shown as installed.
- **What Settings or the device offer asked for** is shown as well, with the packages' names as its title. It has no
  notification of Agora's and is not in the history. A component's setup, which is a request of its own right after its packages,
  is shown when it begins.
- **What a cancel says.** yay and a component's command ask for several things one after the other, and a cancel takes back only
  the one that runs: "What was being downloaded or installed was removed. What was installed before that stays.".
- **After a restart** nothing is left to follow, so a job that ran until then is shown as cut off, also when its pacman came to
  its end before the computer switched off. Retry finds that part done then.

For this Agora keeps a note of each job that runs in `~/.local/state/yggdrasil/agora/running/`: its title, its steps and the one
it is on, written when a step starts and gone when the job is over. `~/.local/state/yggdrasil/agora/seen` names what was shown.
A lock on the note ends with its Agora, so of two Agoras that are open one has the job. Without a note, or with a damaged one,
the packages' names are the title. Tested in `packages/market/src/again.rs` and `src/main.rs`: a job that runs on, that ended
and that was killed; missing and damaged notes; a full update, an install that began with one, a removal of several things, a
component and yay, each ended in every step; a cancel; an Agora that is killed in the middle of a job; the cards and their Retry.

## Editions
One catalog can serve several operating systems. The edition is the integration's `edition`, else `ID=` in `/etc/os-release` (`AGORA_EDITION=NAME` tries another one). An entry with `"editions": ["NAME"]` is listed only there, and one without `editions` everywhere. An add-on takes `editions` like any entry, so an app can have add-ons that only one edition lists. Repositories users add cannot set `editions`.

## Updates
The Updates page does not trust pacman's local database, which is only as fresh as the last `pacman -Sy`. It looks for itself,
in the background and again every half hour while the window is open: the repositories through a private pacman database (like
`checkupdates`; kept between checks in the session's runtime folder, `$XDG_RUNTIME_DIR/yggdrasil-updates`, the user's alone
(used only when that runtime folder is a real folder of the user's with no group or other permission bits, never by root; in
memory when it is logind's, `/run/user/UID`), and shared with Settings > General > Software Update; each of its lists that the
system's own is up to date for is a link to the system's list, as pacman asks a mirror only for a list newer than its file,
which for a link is the system list's time, so only the lists the mirrors changed since the system synced are downloaded, and
only those take memory; one check at a time, and one that waits over two minutes for the other reads the private database as the
other has it, without a refresh, while one that cannot use it otherwise reads pacman's own databases; refreshed under `fakeroot`
with a copy of pacman.conf, written whole by each check, that does not check signatures, because without root the keyring cannot
be read, and leaves out `DownloadUser`, as pacman cannot switch to that user without root; the list is only names and versions,
a line holding anything else is dropped, and the update itself still checks everything), then the AUR with `yay -Qua` and those same
lists. **The system's own builds** (the `local_builds` list in its catalog and the folders in the integration's `own_builds`, on
Labyrinth `/usr/share/labyrinth/pkgbuilds`: Sarina, Heimdall, Limbo, the WhiteSur themes ...) are left out, because the AUR has
unrelated packages with the same names (a different `heimdall-git`, a different WhiteSur version).

- **An update that closes a security hole stands at the top**, under "Security fixes", with what was wrong, how bad it is and the
  bulletin's name ("Any program could read the notes (medium, LSB-2027-001)"). It is in "All updates" as well, and Update all takes
  it like any other. The words come from the operating system's own list, which its integration names together with the key the list
  is signed with (`security`, `security_key`, [INTEGRATIONS.md](INTEGRATIONS.md)). Agora fetches it after the look for updates, only
  when one is waiting and at most every six hours; the request says nothing about this computer. `gpgv` checks the signature each time
  the list is read. A list without a good one, or signed before the one in `~/.local/state/agora`, is not used, and the last good one
  stays (`packages/market/src/holes.rs`). This works without Heimdall, which reads the same list.

  ![The Updates page: two updates that close security holes stand above the others (a made-up system)](../assets/screenshots/marketplace-updates.png)

- **A package that takes the place of an old one is an update too.** When a repository's package replaces an installed one
  (pacman's "Replace X with os/Y?"), the page has one line for it: the new name, the versions, and "replaces X". It counts like
  any other, here and in Settings > General > Software Update ([packages/updates](../packages/updates/README.md)).
- **yay asks the AUR only about what no repository has**, by the lists the look has just fetched. When nothing of that kind is
  installed, yay is not started. When a repository has no list, every package installed from it would pass for one of the AUR's:
  then the AUR is not asked at all, and the page says so.
- **When the AUR could not be asked, the line at the top says it**: "No known updates (the apps from the AUR couldn't be
  checked: it didn't respond)", or that it isn't accepting more requests from your internet connection for now. It never says "Everything is up
  to date" then.

**What the last update left to do** stands under the page's heading for as long as it is so (`packages/market/src/after.rs`); the panel
says it once when it happens ([NOTIFICATIONS.md](NOTIFICATIONS.md), "After an update"):

- **Something to repair:** the operating system's note with its title and text, and the command that repairs it, with **Copy**. Agora
  shows that command and never runs it. The card is red while this computer may not start again, and says that a regular
  update won't fix this; else it is amber. When the note cannot be read there is no command, and the card says: "Don't restart yet. Ask for
  help first."
- **"Restart to finish the update"**, with **Restart**: the running kernel was replaced, or the loaded NVIDIA driver is not the
  installed one any more. After a new kernel it says that this computer keeps running the old one, so I can finish my work first. The
  button brings the panel's countdown, as Restart in the start menu does (`yggdrasil-panelctl restart`), and where no panel answers it
  runs `yggdrasil-logout reboot`. The card is not there while this computer may not start again.

Neither is there while Agora's own update runs, which may be the repair, and no restart is proposed while anything changes packages
(pacman's lock, a job of Agora's). The page looks for these things when it is drawn, at once when its window gets the focus and when a
job of Agora's has ended. An untouched page looks again every ten seconds while one of the cards is there, or while a restart waits for
the end of what changes packages; without that it draws nothing.

**Update all** is one job of three steps. The bar has a share for the first, and for each of the others when the page knew of
something for it:

1. The repositories, by pacman alone: `pacman -Syu --noconfirm` through `pkg-root`. pacman takes nothing from the AUR, so nothing
   is held back from it, and an old package that a repository's one replaces is replaced. What `/etc/pacman.conf` ignores stays
   ignored. This step decides whether the update went in: when it fails, nothing after it runs.
2. What joined the operating system ("New in the system" below).
3. The apps from the AUR: `yay -Sua --noconfirm --sudo /usr/lib/agora/sudo --ignore <what it must leave alone>`, which refreshes no
   package list and updates nothing of the repositories. What came from outside them is worked out only when this step begins, with
   the lists the first step fetched. When none of it is the AUR's to update, yay is not started. yay's root steps go through
   `pkg-root` (`pacman -S` for what a build needs, `pacman -U` for what it built: package files only, `--config /etc/pacman.conf` only).

What the AUR's step could not do does not make the update a failure, because the system is updated by then:

- An app that could not be built is named: "The update is finished, but spotify from the AUR couldn't be updated". yay's own words are
  under Show details.
- An AUR that did not answer: "The update is finished, but the apps from the AUR couldn't be checked", with the reason.

The next press then begins with the AUR's step, as long as the page lists nothing else that waits. When nothing at all is
listed, because the AUR could not be asked, the page offers Check again until it answers.

One helper runs the root steps of all three, so the password is asked once ("One password" below). The card has no Cancel
(stopping a system upgrade half-way is not safe).

What Update all leaves alone: only a package installed from outside every repository that is not known to come from
the AUR (an own build made on this computer, something installed by hand), since yay would replace it with an AUR package of the
same name. One case stays: yay does build the AUR's package of that name when an app from the AUR needs a newer version of it.
What pacman.conf ignores is left alone too, and not counted. After a job Agora also reads the operating system's catalog again when an update replaced it, so new apps show without
closing the window.

The Updates page says which updates Update all will hold back. An AUR update for a package on that list
(installed by hand with yay, for example) is not counted with the rest, where it would show as waiting forever. It is
listed under **Held back** with the reason: it was installed outside Agora, so its updates are held back, and an AUR package of
the same name cannot replace it. Each such package has two choices:

- **Always update from the AUR** adds it to Agora's own list (`~/.local/state/agora/aur-installed`, the same list an
  install from the AUR goes to). The next Update all takes it.
- **Keep holding it back** is remembered in `~/.local/state/agora/aur-kept`. The row stays, marked "You chose to hold this back",
  and is not asked about again.

Held-back updates are not counted in the Updates badge.

**New in the system** ("New in Labyrinth OS"). An update brings newer versions of what is installed, never a package that is
new to the system, so what became part of the operating system later would not come by itself. The `joined` command of the
`packages` integration names the packages that belong to the system and are not on this computer
([INTEGRATIONS.md](INTEGRATIONS.md)). The page lists them above the updates, each with the app's name and line from the system's
catalog, or with the package's own name and description when the catalog does not have it. They are counted neither in the badge
nor in "N packages can be updated". When there is no update, Settings > General > Software Update says how many wait.

- **Update all installs them after the update**, as the second step of the same job: one `pacman -S --needed` with their names,
  through the same root helper, so the password is asked once, and as packages installed on purpose. What joined is asked
  again when that step begins, because the list comes with the update; most of the time there is nothing.
- **To undo it, all of that is one update.** When the update changed something, this step takes no snapshots of its own (it
  runs with snap-pac's `SNAP_PAC_SKIP=y`), so Safe Mode's **Undo the last update** goes back to before the update and not to
  between the two. pacman's log says whether it changed something. When it did not, the new packages have snapshots of their own,
  as any install has.
- **With nothing to update**, the button says "Install new software". It starts the same job, the full update first, so nothing
  new is installed onto a system that is half updated.
- **One that cannot be installed keeps none of the others away.** When they do not go in together, each is tried by itself. The
  update before them is done and stays done. The card and the notification name what stayed out, with pacman's own short reason:
  "some of the new software for Labyrinth OS couldn't be installed: Limbo (conflicting files)". The page still lists it, and the next
  update tries it again. After a password box that was dismissed nothing more is tried, nor after two of them by
  themselves that no server answered: with the network gone, each further one would only wait for all of them again.
- **After an update in a terminal**, the next look for updates finds them.
- **One that is not wanted** is removed afterwards like any app: the operating system's command leaves out what was removed
  here, so it does not come back. A name in `IgnorePkg` in `/etc/pacman.conf` keeps it out from the start.

Without the key the page has no such group. Tested in `packages/market/src/install.rs`, with a stand-in for pacman that answers
and writes its log as the real one does (after the update and asked for at that moment, with snapshots of their own or without,
each by itself, pacman's reason, a refused password, a network that is gone, not when the repositories' part failed, one install
that `pkg-root` accepts; once also in a namespace of its own (`unshare -rm`) with a made-up `/usr/share` and `/var/log`, so that
the files Agora really reads are covered), in `src/catalog.rs` (a look for updates asks
whichever `packages` file has the key, and whose words describe them) and in `src/main.rs` (the group on the page, the button
and the steps it runs, the card, the notification).

The steps of Update all are tested there too: a stand-in yay with the real one's words (an app that does not build, an AUR that
does not answer or refuses, a refused password, a cancel in each step), and what the bar and the card show. I also ran the job in
a container without a network, with the real pacman, yay 13, `pkg-root` and sudo stand-in, made-up repositories and a made-up AUR.
It began without any package list. The old package was replaced, the one named in `IgnorePkg` stayed, and one made by hand was not
taken from the AUR, which had a higher version under its name. The app from the AUR was updated when the AUR answered; when it
refused, was silent, or had one that does not build, the update was done and the card named what was left.

A component (the operating system's own optional software) asks once as well: the sudo stand-in sends every pacman
command through `pkg-root`, whoever started it, and the component's own root steps (setup commands, groups, services) are one
`COMPONENT setup ID...` step that `pkg-root` runs (packages/agora-helpers/README.md). The whole install runs under the sudo stand-in as a broker, which makes every request in it, the component command's
and its yay's, so a component with parts from the AUR asks once too (polkit remembers the password for the one program that asked). Before, a device offer's install asked at
each of yay's steps, and each setup command, group or service asked on its own.

One password for every install while Agora is open: Agora itself is the broker now. It listens at
`/run/user/UID/agora/broker-PID.sock` (its own process id; the folder 0700, the socket 0600) and gives every job
`AGORA_SUDO_BROKER`, so each request of yay's or the component command's sudo stand-in comes to Agora, which starts pkexec
itself (with pkg-root and the job's cancel file, as the stand-in would) and reads what it prints into the job. Only programs
started by Agora, of the same user, are answered (`pkg_root::broker::serve`). Those requests go to one helper Agora keeps for
a while (`pkexec /usr/lib/agora/pkg-root --serve`, YGG-95): the password is asked when it starts, and it
runs every pkg-root request of Agora's installs and updates until 15 minutes after the last one, 30 minutes at most, and
ends when Agora closes (a pacman it began goes on: "When the desktop ends in the middle"). Each request is a fresh run of pkg-root with all its rules; the helper's input and output are
Agora's pipes alone. A repository install, reinstall, removal or update goes the same way (as the stand-in's `pacman`). With a
pkg-root too old to serve, each request is plain pkexec, and polkit keeps the password about five minutes for Agora. Before, each install had a new program asking (a new stand-in or a broker of its own), and an
AUR install asked a second time for marking the package as installed on purpose (`pacman -D --asexplicit`). Without a runtime
folder Agora cannot listen, and each install asks for itself as before; Update all then asks twice, once for Agora (the repositories
and what joined the system) and once for yay.

### A step that stalls, and what jobs printed (YGG-194)

A running job that prints nothing for four minutes says so on its card: "No progress for N minutes". The case that
prompted it: `waydroid init` stopped mid-download when the internet dropped and ran on for ever. An install or a removal
then has **Retry** beside Cancel. Retry cancels the job (removing what it had, as Cancel does) and starts the same job
again. Update all has no Cancel, so its card only says it might still be working. Every job's output is kept when it ends, in
`~/.local/state/yggdrasil/agora/jobs/` (the newest 20; its first line says what it was and how it ended). Activity lists
them under **Earlier activity**, and **Show output** opens one in a window, also after Agora was closed. Tested: the stall
check (silence, a new line, a job that waits or ended), and the kept files and their pruning.

Downloads in Agora's AUR builds give up on a dead server. Without that, a download that stops mid-way would hold Update all for ever, because makepkg's curl has no low-speed limit.
Every yay run of Agora's gets `--makepkgconf ~/.cache/yggdrasil/agora/makepkg.conf`. That file reads the system's settings in
makepkg's own order (`/etc/makepkg.conf`, `/etc/makepkg.conf.d/*.conf`, then the account's own `makepkg.conf`) and adds
`--speed-limit 1024 --speed-time 60` to curl's http and https agents. A download that sends under 1 KB/s for a minute then
ends with an error, after curl's own retries. A test sources the file with bash and checks every agent and the system's
settings.

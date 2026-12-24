# yggdrasil-portal

Yggdrasil's backend for xdg-desktop-portal: what programs (sandboxed or not) ask the desktop for through the portal.

| Interface | What it does |
| --- | --- |
| `FileChooser` (`src/main.rs`) | Minos as every program's open and save dialog (`minos --pick`), opening where the same program last picked from |
| `Settings` (`src/settings.rs`) | dark or light, and the accent colour, followed live |
| `ScreenCast` (`src/screencast.rs`) | screen sharing: the share picker asks which screens, `yggdrasil-screencast` publishes each as a PipeWire stream ([packages/screencast](../screencast/README.md)) |
| `Screenshot` (`src/screenshot.rs`) | a screenshot of the whole desktop (grim) or, when the program asks for it to be interactive, of what the person chooses (`yggdrasil-shot --portal`); a colour the person picks (`yggdrasil-colorpicker --portal`) |
| `Request` | a program that gives up closes the dialog or tool it opened |

Which backend answers what is set in `data/yggdrasil-compositor-portals.conf`, which xdg-desktop-portal reads for the
session (its desktop names are `Yggdrasil-Compositor:Yggdrasil`): the interfaces above are Yggdrasil's, passwords are
gnome-keyring's, the rest is the GTK backend's, and global shortcuts through the portal have no backend.

While a screen is shared the bar says so: the portal writes `~/.local/state/yggdrasil/screen-sharing.json` whenever sharing
starts or stops (and "off" when it starts, so a portal that ended leaves no stale pill), and the bar's screen sharing item
(`data/screen-sharing.conf`, a `bar-item` integration, docs/INTEGRATIONS.md) shows a red "Sharing" pill with the screen-shared
icon. It is one of the bar's signs: it never goes behind the bar's arrow and has no switch in Settings. Its card names each
program (by its menu entry, else "A program") with the screens it sees, and **Stop sharing** runs
`yggdrasil-portal --stop-sharing`, which asks the running portal (`org.yggdrasil.ScreenSharing.StopAll` at
`/org/yggdrasil/ScreenSharing`) to end every share at once; each session then says Closed, so the program knows.

Screenshots and colours for programs leave the person's things alone: no copy to the clipboard, nothing in Pictures, the
colour history or the notifications. A screenshot is a file of the portal's own in the runtime folder
(`$XDG_RUNTIME_DIR/yggdrasil-portal/screenshots`, this user's only; the newest ten kept, all gone at log-out). The Screenshot
interface is version 1: the portal frontend asks the person itself before a sandboxed program's screenshot that is not
interactive.

## Tests

`cargo test`: the unit tests (among them the bar item's JSON read back as the panel reads it, and the shipped item reading the
file the portal writes), and `tests/screenshot.rs` on a D-Bus of the test's own with stand-ins for grim,
yggdrasil-shot and yggdrasil-colorpicker: a whole-desktop screenshot (in the portal's own folder, the folder this user's
only), an interactive one, a cancel (no file left), only the newest ten kept, a colour, a cancelled pick, and a pick the
program closes while the picker is open. Screen sharing is tested end to end in `packages/screencast/tests`. Skipped where
dbus-daemon is not installed, except in CI (`YGGDRASIL_TEST_PORTAL_REQUIRED`).

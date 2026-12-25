# Yggdrasil's look for other programs: `yggdrasil-theme`

Everything Yggdrasil writes itself (the panel, Settings, Minos, the Marketplace, the lock and login screens, the polkit box, the compositor) draws its own look from one palette
(`packages/yggdrasil-ui/src/theme.rs`). `yggdrasil-theme` (`packages/theme`) gives the programs it does **not** write, Qt, KDE and GTK programs, and the mouse pointer, the same look.
It needs no other theme package.

| Part | How |
| --- | --- |
| **Colours for Qt and KDE programs** | a KDE colour scheme (`YggdrasilDark`, `YggdrasilLight`) made from the palette and the accent colour, with Qt's own **Fusion** style. No Kvantum, Breeze or other style. |
| **GTK programs** | the theme `Yggdrasil`: for GTK 3, GTK's own Adwaita with Yggdrasil's colours; for GTK 4, GTK's own theme with its fixed greys and blues replaced by Yggdrasil's greys and the accent (done when the package is built, from the GTK that is installed; plain CSS afterwards). Libadwaita programs (Ghostty and most GNOME programs) read the colours in `~/.config/gtk-4.0/gtk.css`, which `ygg-theme` writes in the accent. |
| **Window buttons in GTK programs** | minimize, maximize and close in the look of the layout chosen in Settings > Appearance > Layout: round lights in the macOS-style one, Windows 11's glyphs in the Windows-style one, as Yggdrasil's own apps draw them. See [Window buttons](#window-buttons). |
| **The mouse pointer** | the `Yggdrasil` cursor theme, drawn by `ygg-cursors` (22 shapes, 96 names, 5 sizes, an animated busy ring): white shapes with a dark purple outline so they read on any background. It is everyone's default; another installed cursor theme can be chosen in Settings > Appearance > Icons, **Pointer** (kept as `cursor` in `~/.config/yggdrasil/appearance.conf`, switched at once with `ygg-theme cursor NAME`). Labyrinth ships no other cursor theme. |

## `ygg-theme`
- `ygg-theme apply [--dark|--light] [--accent R,G,B]`: writes the choice into `~/.config/yggdrasil/appearance.conf` (style, accent; the icon pack and pointer kept there are left as they are), the GTK settings and stylesheets, the pointer setting and `~/.config/environment.d/50-yggdrasil-cursor.conf`; then tells running programs itself: `gsettings` for GTK programs and, where `xsettingsd` is set up, a reload for X11 programs. No KDE tool is called. Only when a program built on KDE's libraries is installed (KDE's settings library `libKF6ConfigCore`, or KDE's Flatpak runtime: ghostwriter, Krita) does it also write KDE's files for that program: the colour scheme into `~/.local/share/color-schemes` and its colours, accent and icon pack into `~/.config/kdeglobals`, and the pointer into `~/.config/kcminputrc`. Nothing of Yggdrasil's reads them. Yggdrasil's portal (`yggdrasil-portal`) notices a change in Settings > Appearance by itself and passes dark or light and the accent on to programs that ask the portal. Anything you added to your own GTK stylesheet below its marker line is kept.
- Settings > Appearance (dark or light, the accent colour) and the notch's dark-mode switch call it, so a change shows in every program. The accents to choose from are `ACCENTS` in `packages/settings/src/sys.rs`; a new one stands out at 3:1 or more on both styles' grounds (`the_new_accents_stand_out_in_both_styles`). What is written on an accent is white or near-black (docs/ACCESSIBILITY.md).
- `ygg-theme buttons` writes the window buttons' part of both GTK stylesheets for the layout and contrast in `~/.config/yggdrasil/panel.conf` (`apply` writes it too). Settings runs it when the layout or high contrast changes, and the session at every sign-in, before it starts any program; when the part is there already as it should be, nothing is written.
- `ygg-theme scheme|gtk|gtk3-theme ...` print the files (the GTK themes are what the package installs; the KDE colour scheme is not installed system-wide).
- `ygg-theme cursor [NAME]` prints the pointer theme in use or switches to an installed one: every place programs read it from (GTK and Qt settings, xsettingsd, `environment.d`, gsettings) and, at once, the running compositor (through yggdrasil-wm: its control socket's `cursor-theme`) and the session's environment. A theme that is later removed falls back to Yggdrasil's. `ygg-theme apply` keeps the chosen pointer and the chosen icon pack.
- `ygg-cursors OUTDIR [--preview]` draws the cursor theme (the package runs it at build time). It is Rust; the drawing, the shrinking and the help cursor's "?" are translated from Pillow (see `packages/theme/README.md`), and nothing of Python is needed.

## Window buttons
GTK 3, GTK 4 and libadwaita programs draw their own title bar. Which buttons it has and where is a setting, and both layouts want the same (minimize, maximize, close, at the right); how they look only a stylesheet can say. So `ygg-theme` keeps the rules (`packages/theme/src/buttons/`) in `~/.config/gtk-3.0/gtk.css` and `~/.config/gtk-4.0/gtk.css`, between the marks `window buttons, written by ygg-theme` and `end of the window buttons`.

- **The rest of the file stays as it is**, byte for byte. The part stands above the line `yours below this line`, so your own rules come later and win; in a file with neither mark it is added at the end. The file is replaced in one step. A `gtk.css` that is a link leading out of `~/.config` (dotfiles kept elsewhere) is left alone and `ygg-theme` says so: copy the part in by hand there if you want it.
- **States**: under the pointer, pressed, and unfocused (grey lights, or dimmed glyphs). High contrast (Settings > Accessibility) shows the symbols in the lights at all times, puts a line round each light and round the button under the pointer, and dims nothing. A light has 24 pixels of room to click, a Windows-style button 46; the names a screen reader says are GTK's own.
- **A program that is open keeps its buttons until it is started again.** GTK reads the user's stylesheet once, when the program starts, and changing the theme's name while it runs reloads the theme but not that file. After a switch, while a GTK program is open, Settings says under the layouts: "Some programs that are already open change when they are next started."
- **Checked with** GTK 3.24.52, GTK 4.24.2, libadwaita 1.10.0 and Ghostty 1.4.0. The selectors are `button.titlebutton` in GTK 3 and `windowcontrols > button` in GTK 4 and libadwaita. In GTK 3 only the light under the pointer shows its symbol, not all three.

| Other programs | Their buttons |
| --- | --- |
| Yggdrasil's own apps | their own, in the layout's look; open windows change at once |
| Programs the compositor draws the buttons for (most Qt programs; checked with Qt Assistant) | the compositor's, in the layout's look; open windows change at once |
| Programs that draw a frame of their own without GTK (Chromium-based browsers, Electron apps such as VS Code, Steam) | not Yggdrasil's to set; not checked one by one |
| Flatpak programs | the layout's only when their sandbox lets them read `~/.config/gtk-3.0` and `~/.config/gtk-4.0`; not checked |
| Ghostty with a `gtk-custom-css` of its own that styles the buttons | what that file says: Ghostty loads it after the user's stylesheet |

## Why this and not a bigger theme
Lightweight (a few text files and one small cursor set, nothing running), stable (it uses Qt's and GTK's own styles, which every release keeps working), secure and private (nothing is downloaded, no third-party theme code or scripts are installed or run, no network), and one palette for everything.

## Known limitations
- Neither KDE's platform theme (`plasma-integration`) nor `qt6ct` is installed. The session sets `QT_QPA_PLATFORMTHEME=xdgdesktopportal` unless I set a platform theme of my own (`packages/session/src/own_session.rs`, `UNLESS_SET`): Qt's own portal theme, which gives plain Qt programs dark or light and the accent, not every colour of the scheme. Programs built on KDE's libraries read the full scheme from `kdeglobals` (written only while one is installed). How closely each Qt program matches has not been checked.
- A light variant exists but has had much less use than the dark one; check it before relying on it.
- GTK 4 programs that do not use libadwaita get GTK's own shapes in Yggdrasil's colours; the accent in the system theme file is the default purple (a changed accent reaches them only through `~/.config/gtk-4.0/gtk.css`, which GTK 4 loads after the theme, so it does, but some small parts of GTK's theme keep their built-in values).
- In one program (pavucontrol) the volume slider's knob is not visible; a plain GTK 4 slider is fine.
- Whether the login screen (`yggdrasil-greeter` under greetd) shows the Yggdrasil cursors has not been checked (the system-wide default pointer is Adwaita).

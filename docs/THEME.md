# Yggdrasil's look for other programs: `yggdrasil-theme`

Everything Yggdrasil writes itself (the panel, Settings, Minos, the Marketplace, the lock and login screens, the polkit box, the compositor) draws its own look from one palette
(`packages/yggdrasil-ui/src/theme.rs`; its colours come from the scheme in use, see [Colour schemes](#colour-schemes)). `yggdrasil-theme` (`packages/theme`) gives the programs it does **not** write, Qt, KDE and GTK programs, and the mouse pointer, the same look.
It needs no other theme package.

| Part | How |
| --- | --- |
| **Colours for Qt and KDE programs** | a KDE colour scheme (`YggdrasilDark`, `YggdrasilLight`) made from the palette and the accent colour, with Qt's own **Fusion** style. No Kvantum, Breeze or other style. |
| **GTK programs** | the theme `Yggdrasil`: for GTK 3, GTK's own Adwaita with Yggdrasil's colours; for GTK 4, GTK's own theme with its fixed greys and blues replaced by Yggdrasil's greys and the accent (done when the package is built, from the GTK that is installed; plain CSS afterwards). Libadwaita programs (Ghostty and most GNOME programs) read the colours in `~/.config/gtk-4.0/gtk.css`, which `ygg-theme` writes in the accent. |
| **Window buttons in GTK programs** | minimize, maximize and close in the look of the layout chosen in Settings > Appearance > Layout: round lights in the macOS-style one, Windows 11's glyphs in the Windows-style one, as Yggdrasil's own apps draw them. See [Window buttons](#window-buttons). |
| **The mouse pointer** | the `Yggdrasil` cursor theme, drawn by `ygg-cursors` (22 shapes, 96 names, 5 sizes, an animated busy ring): white shapes with a dark purple outline so they read on any background. It is everyone's default; another installed cursor theme can be chosen in Settings > Appearance > Icons, **Pointer** (kept as `cursor` in `~/.config/yggdrasil/appearance.conf`, switched at once with `ygg-theme cursor NAME`). Labyrinth ships no other cursor theme. |

## `ygg-theme`
- `ygg-theme apply [--dark|--light] [--scheme NAME] [--accent R,G,B|usual] [--wallpaper]`: writes the choice into `~/.config/yggdrasil/appearance.conf` (style, scheme, accent; every other line there is left as it is; with `--wallpaper`, as the panel runs it, only what goes with the wallpaper is changed: [CONTRACTS.md](CONTRACTS.md), "The appearance file"), the GTK settings and stylesheets, the pointer setting and `~/.config/environment.d/50-yggdrasil-cursor.conf`; then tells running programs itself: `gsettings` for GTK programs and, where `xsettingsd` is set up, a reload for X11 programs. No KDE tool is called. Only when a program built on KDE's libraries is installed (KDE's settings library `libKF6ConfigCore`, or KDE's Flatpak runtime: ghostwriter, Krita) does it also write KDE's files for that program: the colour scheme into `~/.local/share/color-schemes` and its colours, accent and icon pack into `~/.config/kdeglobals`, and the pointer into `~/.config/kcminputrc`. Nothing of Yggdrasil's reads them. Yggdrasil's portal (`yggdrasil-portal`) notices a change in Settings > Appearance by itself and passes dark or light and the accent on to programs that ask the portal. Anything you added to your own GTK stylesheet below its marker line is kept.
- Settings > Appearance (dark or light, the colour scheme, the accent colour) and the notch's dark-mode switch call it, so a change shows in every program. The accents to choose from are `ACCENTS` in `packages/settings/src/sys.rs`; a new one stands out at 3:1 or more on both styles' grounds (`the_new_accents_stand_out_in_both_styles`). What is written on an accent is white or near-black (docs/ACCESSIBILITY.md).
- `ygg-theme buttons` writes the window buttons' part of both GTK stylesheets for the layout and contrast in `~/.config/yggdrasil/panel.conf` (`apply` writes it too), and tells GTK the side the buttons are on (below). Settings runs it when the layout or high contrast changes, and the session at every sign-in, before it starts any program; when the part is there already as it should be, nothing is written.
- `ygg-theme scheme|gtk|gtk3-theme ...` print the files (the GTK themes are what the package installs; the KDE colour scheme is not installed system-wide).
- `ygg-theme cursor [NAME]` prints the pointer theme in use or switches to an installed one: every place programs read it from (GTK and Qt settings, xsettingsd, `environment.d`, gsettings) and, at once, the running compositor (through yggdrasil-wm: its control socket's `cursor-theme`) and the session's environment. A theme that is later removed falls back to Yggdrasil's. `ygg-theme apply` keeps the chosen pointer and the chosen icon pack.
- `ygg-cursors OUTDIR [--preview]` draws the cursor theme (the package runs it at build time). It is Rust; the drawing, the shrinking and the help cursor's "?" are translated from Pillow (see `packages/theme/README.md`), and nothing of Python is needed.

## Colour schemes
A scheme is a set of colours for the dark style and one for the light: the grounds of windows, lists, header strips and fields, lines, text and dim text, the row under the pointer, the signs of folders and files, red, amber and green, the highlight, and an accent of its own. All of them stand in one table, `packages/yggdrasil-conf/src/scheme.rs`, and every program in this repository reads that. Saga, Icarus and Apollo live in repositories of their own and get the schemes when each takes the newer `yggdrasil-ui`; until then they have a scheme's accent on the usual grounds.

| Scheme | What it is |
| --- | --- |
| **Yggdrasil** (`yggdrasil`) | the usual colours; its accent is the operating system's |
| **Aizome** (`aizome`) | indigo and unbleached cloth; the accent is blue-green in the dark style, indigo in the light one |
| **Shu-urushi** (`urushi`) | vermilion lacquer and ink |
| **Momiji** (`momiji`) | maple leaves and blue hills |

- **Choosing one**: Settings > Appearance > Color scheme, or `ygg-theme apply --scheme NAME`. It comes with its own accent; another one can be chosen after that and stays until the next scheme (the one colour that is the scheme's own for the style in use counts as not chosen). In the other style a scheme's own accent is another one, and it follows by itself; what is dark in both styles (the notch and Fylgja, notifications, the lock screen, the window switcher, a few apps) has the dark style's. The file is `appearance.conf` ([CONTRACTS.md](CONTRACTS.md)): `scheme = NAME`, no line for the usual one.
- **Where it shows**: Yggdrasil's apps (`theme::palette_of`), the panel (`packages/panel/src/tones.rs`: no other file there writes a colour as numbers, and a test holds that), the lock screen (`design::Tones`: a scheme's dark colours, whatever the style), the window switcher and the question for a workspace's profile (`packages/compositor/src/switcher.rs`), and through `ygg-theme` GTK 3 and libadwaita programs and those built on KDE's libraries. A plain GTK 4 program keeps the usual grounds and has the accent, and a plain Qt program has dark or light and the accent (see the limitations below). Everything that is open changes at once, but a GTK program at its next start.
- **High contrast goes before every scheme**: its black and white are the same in all of them. The window switcher, the hint and the profile question have the usual dark colours then. The files for GTK, Qt and KDE programs do not follow high contrast.
- **What stays the same in every scheme**: colours that say something (the panel's red for urgent, the amber, red and green of its add-ons and battery in the dark style, the window buttons' lights), the lilac and the green gauge beside the one in the accent, the black of the notch, of Fylgja, of the notifications and of the volume pill with their white words, two of the three choices for the voice wave (the third follows the accent), the paper and wood of the lock screen's doors and the dark its characters fall in, pictures and icons. GTK, Qt and KDE programs have the usual red, amber and green, as much darker or lighter as they need on a scheme's ground, since they write words in them. The login screen has the usual colours: it does not know yet who signs in.
- **A new one** is an entry in the table. Tests hold it to its levels in both styles, with its own accent and accents of every lightness: text at 7:1, dim text and words in amber or red at 4.5:1, signs, lines and the accent at 3:1 (`what_is_written_reads_in_every_scheme`, `a_colour_scheme_s_palettes_read_with_any_accent`, `every_scheme_reads_in_the_panel`, `a_colour_scheme_reads_on_the_lock_screen`, `a_scheme_reaches_the_programs_that_yggdrasil_does_not_write`).

## Window buttons
GTK 3, GTK 4 and libadwaita programs draw their own title bar. Which buttons it has and where is a setting; how they look only a stylesheet can say.

**The side** (Settings > Appearance > Layout > Window buttons, YGG-749) is `gtk-decoration-layout` in GTK 3 and 4's `settings.ini` (X11 programs get it from the compositor's XSETTINGS) and `button-layout` in GNOME's settings: `close,minimize,maximize:` at the left, `:minimize,maximize,close` at the right, with an icon or a menu named there at the other end. `ygg-theme buttons` writes them only where they say something else, and leaves an arrangement of your own (other buttons, another order) alone. Test: `buttons_gives_the_side_to_gtk_and_gnomes_settings`; which program follows while it is open has not been checked.

**The look**: `ygg-theme` keeps the rules (`packages/theme/src/buttons/`) in `~/.config/gtk-3.0/gtk.css` and `~/.config/gtk-4.0/gtk.css`, between the marks `window buttons, written by ygg-theme` and `end of the window buttons`.

- **The rest of the file stays as it is**, byte for byte. The part stands above the line `yours below this line`, so your own rules come later and win; in a file with neither mark it is added at the end. The file is replaced in one step. A `gtk.css` that is a link leading out of `~/.config` (dotfiles kept elsewhere) is left alone and `ygg-theme` says so: copy the part in by hand there if you want it.
- **States**: under the pointer, pressed, and unfocused (grey lights, or dimmed glyphs). High contrast (Settings > Accessibility) shows the symbols in the lights at all times, puts a line round each light and round the button under the pointer, and dims nothing. A light has 24 pixels of room to click, a Windows-style button 46; the names a screen reader says are GTK's own.
- **A program that is open keeps its buttons until it is started again.** GTK reads the user's stylesheet once, when the program starts, and changing the theme's name while it runs reloads the theme but not that file. After a switch, while a GTK program is open, Settings says under the layouts: "Some programs that are already open change when they are next started."
- **Checked with** GTK 3.24.52, GTK 4.24.2, libadwaita 1.10.0 and Ghostty 1.4.0. The selectors are `button.titlebutton` in GTK 3 and `windowcontrols > button` in GTK 4 and libadwaita. In GTK 3 only the light under the pointer shows its symbol, not all three.

| Other programs | Their buttons |
| --- | --- |
| Yggdrasil's own apps | their own, in the layout's look and on the chosen side; open windows change at once |
| Programs the compositor draws the buttons for (most Qt programs; checked with Qt Assistant) | the compositor's, in the layout's look; open windows change at once |
| Programs that draw a frame of their own without GTK (Chromium-based browsers, Electron apps such as VS Code, Steam) | not Yggdrasil's to set; not checked one by one |
| Flatpak programs | the layout's only when their sandbox lets them read `~/.config/gtk-3.0` and `~/.config/gtk-4.0`; not checked |
| Ghostty with a `gtk-custom-css` of its own that styles the buttons | what that file says: Ghostty loads it after the user's stylesheet |

## Small windows in an app

What an app opens inside its own window, a question, a form or what there is to know of a file, comes from one place:
`smallwin::window` in `packages/yggdrasil-ui/src/smallwin.rs`. It has the page's own ground with a line around it and corners of 12
points, the title as a plain line in that ground, 16 points of room on every side and 12 under the title, and buttons with 10 by 4
points around their words. Its smallest text is 12 points. It is never larger than the app's window: what does not fit scrolls, with a
bar that is always seen then. `smallwin::frame` is the same ground and edges for something that covers the page. A test
(`packages/yggdrasil-ui/tests/one_place.rs`) fails when an app makes a window of its own.

Its answers are one line at its end, as in the password window, and `smallwin::answers` makes it. An app only says what each answer is:

| Answer | Where | Look |
| --- | --- | --- |
| `quiet`: it changes nothing (Cancel, Close, Skip) | at the right, before the ones that do something | plain |
| `dangerous`: it deletes something or cannot be undone | after the quiet ones | red words |
| `main`: what the window is for | at the far right | filled with the accent |
| `aside`: it only leads elsewhere, or is a side way | at the left end | plain |

Tab goes through them from left to right. Words that belong to the line (`answers_beside`) stand at its left, or above it where they
do not fit. The buttons are 8 points apart and equally high. Where they do not fit side by side, the asides go above the others, and
where that is still too wide, each button goes below the other at the right.

## Why this and not a bigger theme
Lightweight (a few text files and one small cursor set, nothing running), stable (it uses Qt's and GTK's own styles, which every release keeps working), secure and private (nothing is downloaded, no third-party theme code or scripts are installed or run, no network), and one palette for everything.

## Known limitations
- Neither KDE's platform theme (`plasma-integration`) nor `qt6ct` is installed. The session sets `QT_QPA_PLATFORMTHEME=xdgdesktopportal` unless I set a platform theme of my own (`packages/session/src/own_session.rs`, `UNLESS_SET`): Qt's own portal theme, which gives plain Qt programs dark or light and the accent, not every colour of the scheme. Programs built on KDE's libraries read the full scheme from `kdeglobals` (written only while one is installed). How closely each Qt program matches has not been checked.
- A light variant exists but has had much less use than the dark one; check it before relying on it.
- GTK 4 programs that do not use libadwaita get GTK's own shapes in Yggdrasil's colours; the system theme file has the usual grounds and the default purple. A changed accent reaches them through `~/.config/gtk-4.0/gtk.css`, which GTK 4 loads after the theme; a colour scheme's grounds do not, since GTK's theme names them as numbers.
- The login screen always has the Yggdrasil pointer at its usual size (`greeter-cage` names it, [LOGIN_SCREEN.md](LOGIN_SCREEN.md)): one chosen in Settings is the account's and is not used there. Any other program outside a session gets what `/usr/share/icons/default` names, which is Arch's Adwaita.

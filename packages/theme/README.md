# Yggdrasil's look for other programs: ygg-theme and ygg-cursors (Rust)

`ygg-theme` writes Yggdrasil's colours for the programs Yggdrasil does not write: GTK's settings and colours, the system
GTK 3 and GTK 4 themes, and, only when a program built on KDE's libraries is installed, KDE's colour scheme files. It also
switches the mouse pointer. Settings, the panel (Fylgja) and the package build run it:

    ygg-theme apply [--dark|--light] [--scheme NAME] [--accent R,G,B|usual] [--wallpaper]
                                                        write the colours and the GTK settings for this user
    ygg-theme scheme dark|light [R,G,B]                  print the colour scheme for programs built on KDE's libraries
    ygg-theme gtk dark|light [R,G,B]                     print the GTK colour definitions
    ygg-theme gtk3-theme|gtk4-theme dark|light           print the system GTK 3 or GTK 4 theme file (what the package installs)
    ygg-theme cursor [NAME]                              print the mouse pointer theme, or switch to NAME
    ygg-theme fonts [--check]                            set GTK's and GNOME's font names to the system font, or print the others

`gtk4-theme` reads GTK 4's own theme from the installed libgtk-4, opened at run time, and replaces its colours; without
libgtk-4 it falls back to GTK's own theme underneath with Yggdrasil's surfaces on top. `ygg-theme` gives the pointer to
Yggdrasil's compositor (yggdrasil-wm, its control socket's `cursor-theme NAME SIZE`).

`cargo test`: the colour scheme, the GTK colours, the ini files, GTK 4's theme retinted, and `apply` and `cursor` with and
without programs built on KDE's libraries, and `fonts`, in a scratch home with a stand-in gsettings.

## The default system font

`data/58-yggdrasil-default-font.conf`, installed in `/usr/share/fontconfig/conf.avail` with a link in `conf.default` (Arch's
way: fontconfig's pacman hook links it into `/etc/fonts/conf.d`), prefers Atkinson Hyperlegible for `sans-serif`, `sans` and
`system-ui` and Atkinson Hyperlegible Mono for `monospace`, on a system where no font was chosen. A chosen font
(`56-yggdrasil-font.conf`) wins; the package depends on the two fonts. Its test is in yggdrasil-conf (`fonts.rs`,
`the_default_file_names_the_defaults`), next to the list it must match. Details: docs/APPS_SETTINGS.md, Appearance > Fonts.

GTK and GNOME's settings keep a font name of their own, which GTK 4, libadwaita and Electron programs and the desktop portal
read instead of fontconfig's generic names. `data/90_yggdrasil.gschema.override` names the same defaults there (`font-name`
and `document-font-name` Atkinson Hyperlegible 11, `monospace-font-name` Atkinson Hyperlegible Mono 11; its test is
yggdrasil-conf's `the_gnome_defaults_name_the_defaults`), and `ygg-theme fonts`, which Settings runs when a font is chosen,
writes the choice in effect (read from the two fontconfig files) as `gtk-font-name` in GTK 3 and 4's settings.ini, in
xsettingsd's file when there is one, and with `gsettings` in those three, each in the size it had (11 where it had none);
`ygg-theme fonts --check` prints the other families named in those places, one a line, and writes nothing. Its tests: `fonts_gives_the_system_font_to_gtk_and_gnomes_settings` (a scratch home and a gsettings stand-in) and
`gsettings_takes_a_font_name_as_fonts_gives_it` (gsettings on its in-memory backend).

## Window buttons

`ygg-theme buttons` (`src/buttons.rs`, the rules in `src/buttons/*.css`) writes how GTK programs draw minimize, maximize and
close, in the desktop's layout, into a marked part of both gtk.css files; what it does and what it leaves alone is in
[docs/THEME.md](../../docs/THEME.md#window-buttons). Its tests are the five `window_buttons` ones in `tests/ygg_theme.rs`.

## ygg-cursors

`ygg-cursors OUTDIR [--preview]` draws the cursor theme (the package runs it when it is built): 22 shapes, 96 names, five
sizes, an animated busy ring, written as X cursor files (the crate in `cursors/`). It draws with the parts of Pillow 13.0 I
translated to Rust (`cursors/src/NOTICE-Pillow` has Pillow's licence and what was translated):

- the drawing at 8x (`draw.rs`): ImageDraw's polygon fill, lines and wide lines with curved joints, filled ellipses and
  ellipse outlines, pie slices, arcs and rounded rectangles, from libImaging/Draw.c and ImageDraw.py, with C's float and
  double arithmetic kept as it was;
- the shrinking (`resample.rs`): Lanczos in 22-bit fixed point on premultiplied colour, and the sheet's alpha compositing;
- the help cursor's "?" (`text.rs`): the font fc-match names for sans-serif:bold, opened with FreeType, laid out by libraqm
  when it is there (as Pillow does), rendered and blended as Pillow's font_render and its fill with a mask do; without that
  font, Pillow's own default font (the Aileron subset Pillow carries, CC0), as Pillow fell back to it. libfreetype and
  libraqm are opened at run time, only for the help cursor.

Known limitations: a font whose "?" comes as a bitmap other than 8-bit grey (mono, 2- and 4-bit, colour) draws no "?";
fc-match does not give such fonts for sans-serif:bold.

`ygg-cursors` is its own crate so it can be built at opt-level 3 while `ygg-theme` stays built for size (`Cargo.toml`: one
workspace, both crates built, tested and checked from this folder). Up to four threads draw the frames: as many as the CPUs it
may use, fewer when the build asks for fewer jobs (make's `-jN` in `MAKEFLAGS`, as makepkg passes it, or
`CARGO_BUILD_JOBS`); the main thread writes each file as soon as its frames are drawn and draws the help cursor itself
(FreeType is for one thread). The whole theme with its preview takes about 40 ms and 16 MB on my desktop (108 ms and 10 MB on
one thread).

Tests: `cargo test` runs it on a scratch folder (the names programs ask for, five sizes, the 60 frames of the busy cursor,
80 ms each) and checks every cursor file and the preview's pixels against known hashes, without fc-match on the PATH so the
"?" is in Pillow's default font, which needs nothing from the system but
FreeType (the help cursor and the preview are FreeType's own rendering, so they are compared when FreeType is 2.15.0, the
version the hashes were made with), and checks the shrink against Pillow's own loops, tap by tap, on made-up pictures.
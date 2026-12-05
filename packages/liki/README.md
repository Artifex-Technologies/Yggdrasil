# Liki's tools (Rust)

Liki is Yggdrasil's icon pack ([docs/LIKI.md](../../docs/LIKI.md)). Its five tools:

| Tool | Installed as | For |
| --- | --- | --- |
| `liki-build` | `/usr/bin/liki-build` | the pack: Yggdrasil's own glyphs and the installed apps' logos (Simple Icons) as SVG, in a shape and a style; the package runs it with `--natives-only`, Settings > Appearance > Icons runs it ("Make", and `--rebuild` when the accent changes) |
| `liki-icns` | `/usr/bin/liki-icns` | the biggest PNG in a macOS `.icns` (`liki-icon` reads them with the same code) |
| `liki-icon-import` | `/usr/bin/liki-icon-import` | an Android icon pack (`.apk`) as a Linux icon theme; Settings > Appearance > Icons > "Install an icon pack" runs it |
| `liki-icon` | `/usr/bin/liki-icon` | an app's icon replaced by a picture (`.svg`, `.png`, `.icns`), a folder of macOS-style icons imported by their file names, or reset (by hand) |
| `liki-minos-icon` | `/usr/bin/liki-minos-icon` | Minos's icon for the pack in use: nothing for Liki, the pack's own file-manager icon, or the bare logo in the accent; at login, from Settings and the panel |

The pack is only ever read: `liki-icon-import` reads the `.apk` as a zip archive (the end record, ZIP64, data before the
archive, cp437 and UTF-8 names, the Unicode path field, the local headers' checks, overlapping members, CRCs), its compiled
`appfilter.xml` with its own parser, and a plain `appfilter.xml` through libexpat (opened at run time; the package depends on
`expat`). A member is never
read past its stated size.

## What the tools refuse

- A style or accent that is not one (`liki-minos-icon - - plain`, an accent that is not three numbers) is refused; nothing
  given is run as code.
- `liki-build`: a pack name with `[` or `*` in it is taken as it is, never as a pattern; a desktop file with a `/` in its
  `Icon=` is left out (its logo can never be written outside the pack); without `gtk-update-icon-cache` (an optional
  dependency) the build goes on without the cache; `--rebuild` with a damaged `~/.config/labyrinth/brand-pack.json` keeps
  only values that are a shape, a style or a usable pack name, and a file that is not an object counts as no earlier build.
- `liki-icns` reads and checks the input before it opens the output; `liki-icon --import` stops on a broken `.icns` and
  never counts a folder named like a picture as an icon.
- `liki-icon-import`: an unreadable compiled `appfilter.xml` is skipped; a broken deflate stream, a pack cut short, an
  encrypted or unknown kind of member is "error: that is not a zip/apk file" (exit code 1); members are read up to their
  stated size and an `appfilter.xml` over 32 MB is not read, so a small crafted `.apk` cannot take the memory; among an
  app's names of equal length the order is alphabetical, so the same pack always gives the same pictures.

## Known limitations

- An unexpected failure stops a tool with exit code 1 and one line on standard error.
- A pack member compressed with bzip2, LZMA or Zstandard (Android never uses them) makes the pack unreadable. An
  `appfilter.xml` declared in an 8-bit encoding libexpat does not know itself (windows-1252, koi8-r ...) does not parse
  (UTF-8, UTF-16, ISO-8859-1 and US-ASCII do).
- A deflated member whose stream runs on past its stated size is read up to that size.
- A remembered build nested more than 500 levels deep counts as no earlier build.

## Tests

`cargo test`: the tools as programs on scratch folders (the package's natives-only build, a user build with logos, the
accent, remembering and `--rebuild`, a pack name with `[` or `*`, the command line's errors and help, `.icns` files, a pack becoming a theme, junk),
the readers of outside input fed broken data (20 000 changed `.icns` files, 3 000 changed archives, every one of whose
members is checked never to be read past its stated size, 20 000 changed compiled XML documents, 5 000 changed plain ones).
